use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::fd::AsRawFd,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::{AnyThread, ClassType, rc::Retained};
use objc2_foundation::{NSArray, NSError, NSFileHandle, NSString, NSURL};
use objc2_virtualization::{
    VZDirectorySharingDeviceConfiguration, VZDiskImageStorageDeviceAttachment,
    VZEntropyDeviceConfiguration, VZFileHandleSerialPortAttachment, VZGenericPlatformConfiguration,
    VZLinuxBootLoader, VZNetworkDeviceConfiguration, VZSerialPortConfiguration, VZSharedDirectory,
    VZSingleDirectoryShare, VZSocketDeviceConfiguration, VZStorageDeviceConfiguration,
    VZVirtioBlockDeviceConfiguration, VZVirtioConsoleDeviceSerialPortConfiguration,
    VZVirtioEntropyDeviceConfiguration, VZVirtioFileSystemDeviceConfiguration,
    VZVirtioSocketDevice, VZVirtioSocketDeviceConfiguration, VZVirtualMachine,
    VZVirtualMachineConfiguration, VZVirtualMachineState,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::GuestExit;
use tempfile::TempDir;

use super::backend::{
    BackendDriver, BackendHandle, ConsoleTail, Device, DevicePlan, EGRESS_PORT, GuestExitFuture,
    RELAY_PORT, SHA256_BYTES, ShareBinding, VmStream, verify_digest,
};
use super::overlay::{STAGED_SCRATCH_FILE_NAME, StagedScratch};

const QUEUE_LABEL: &str = "com.gitvane.microvm";
const KERNEL_COMMAND_LINE: &str = "console=hvc0 root=/dev/vda rootfstype=squashfs ro";
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const BOOT_TIMEOUT: Duration = Duration::from_secs(30);
const FORCED_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const VSOCK_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const VSOCK_READ_TIMEOUT: Duration = Duration::from_secs(2);
const CONSOLE_READER_NAME: &str = "gitvane-vm-console";
const KERNEL_NAME: &str = "kernel";
const BASE_DISK_NAME: &str = "base-disk";

pub struct VzActor {
    queue: DispatchRetained<DispatchQueue>,
    machine: usize,
    session_id: MicroVmSessionId,
    console_output: UnixStream,
    console_tail: Arc<ConsoleTail>,
    staged_artifacts: Option<TempDir>,
    staged_scratch: Option<StagedScratch>,
}

impl VzActor {
    pub fn start(plan: &DevicePlan) -> Result<BackendHandle> {
        let queue = DispatchQueue::new(QUEUE_LABEL, None);
        let (staged_artifacts, staged_scratch, devices) = stage_artifacts(plan)?;
        let vcpus = plan.vcpus();
        let memory_bytes = plan.memory_bytes();
        let session_id = plan.session_id().clone();
        let (build_tx, build_rx) = mpsc::sync_channel(1);
        let (start_tx, start_rx) = mpsc::sync_channel(1);
        let vm_queue = queue.clone();
        let failure_id = session_id.clone();
        queue.exec_sync(move || {
            let built = configure(&devices, vcpus, memory_bytes, &failure_id).map(
                |(config, console_input, console_output)| {
                    let vm = unsafe {
                        VZVirtualMachine::initWithConfiguration_queue(
                            VZVirtualMachine::alloc(),
                            &config,
                            &vm_queue,
                        )
                    };
                    let pointer = Box::into_raw(Box::new(vm)) as usize;
                    let block = RcBlock::new(move |error: *mut NSError| {
                        let failure = if error.is_null() {
                            None
                        } else {
                            Some(unsafe { (&*error).localizedDescription().to_string() })
                        };
                        let _ = start_tx.send(failure);
                    });
                    let vm = unsafe { &*(pointer as *const Retained<VZVirtualMachine>) };
                    unsafe { vm.startWithCompletionHandler(&block) };
                    (pointer, console_input, console_output)
                },
            );
            let _ = build_tx.send(built);
        });
        let (pointer, mut console_input, console_output) =
            build_rx.recv().map_err(|_| failure(MicroVmStage::Boot, &session_id))??;
        let console_tail = Arc::new(ConsoleTail::new(session_id.clone()));
        let reader_tail = Arc::clone(&console_tail);
        let mut actor = Self {
            queue,
            machine: pointer,
            session_id: session_id.clone(),
            console_output,
            console_tail,
            staged_artifacts: Some(staged_artifacts),
            staged_scratch: Some(staged_scratch),
        };
        let _ = std::thread::Builder::new()
            .name(CONSOLE_READER_NAME.to_owned())
            .spawn(move || {
                let mut bytes = [0_u8; 4096];
                loop {
                    match console_input.read(&mut bytes) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if reader_tail.record(&bytes[..count]).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|_| failure(MicroVmStage::Boot, &session_id))?;
        let start_result = start_rx
            .recv_timeout(BOOT_TIMEOUT)
            .map_err(|_| failure(MicroVmStage::Boot, &session_id))?;
        if let Some(description) = start_result {
            if description.to_ascii_lowercase().contains("entitlement") {
                return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::MissingEntitlement));
            }
            return Err(failure(MicroVmStage::Boot, &session_id));
        }
        let staged = actor
            .staged_scratch
            .as_ref()
            .ok_or_else(|| failure(MicroVmStage::Mount, &session_id))?;
        staged.release()?;
        actor.staged_scratch = None;
        Ok(BackendHandle::from_driver(Box::new(actor)))
    }

    fn state(&self) -> Result<VZVirtualMachineState> {
        let (tx, rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        self.queue.exec_sync(move || {
            let vm = unsafe { &*(pointer as *const Retained<VZVirtualMachine>) };
            let state = unsafe { vm.state() };
            let _ = tx.send(state);
        });
        rx.recv().map_err(|_| failure(MicroVmStage::Stop, &self.session_id))
    }
}

impl BackendDriver for VzActor {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.console_tail.snapshot().map(Some)
    }
    fn share_binding(&self) -> ShareBinding {
        ShareBinding::GuestAttestation
    }

    fn in_process_vm_active(&self) -> Result<bool> {
        Ok(self.state()? != VZVirtualMachineState::Stopped)
    }

    fn stop(&self, grace: Duration) -> Result<GuestExit> {
        if self.state()? == VZVirtualMachineState::Stopped {
            return Ok(GuestExit::Lost);
        }
        let (request_tx, request_rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        self.queue.exec_sync(move || {
            let vm = unsafe { &*(pointer as *const Retained<VZVirtualMachine>) };
            let result = unsafe { vm.requestStopWithError() }.is_ok();
            let _ = request_tx.send(result);
        });
        let requested =
            request_rx.recv().map_err(|_| failure(MicroVmStage::Stop, &self.session_id))?;
        if requested {
            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                if self.state()? == VZVirtualMachineState::Stopped {
                    return Ok(GuestExit::Lost);
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        }
        match self.state()? {
            VZVirtualMachineState::Stopped => return Ok(GuestExit::Lost),
            VZVirtualMachineState::Running | VZVirtualMachineState::Paused => {}
            _ => return Err(failure(MicroVmStage::Stop, &self.session_id)),
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        self.queue.exec_async(move || {
            let vm = unsafe { &*(pointer as *const Retained<VZVirtualMachine>) };
            let block = RcBlock::new(move |error: *mut NSError| {
                let _ = tx.send(error.is_null());
            });
            unsafe { vm.stopWithCompletionHandler(&block) };
        });
        match rx.recv_timeout(FORCED_STOP_TIMEOUT) {
            Ok(true) if self.state()? == VZVirtualMachineState::Stopped => Ok(GuestExit::Lost),
            Ok(_) | Err(_) => Err(failure(MicroVmStage::Stop, &self.session_id)),
        }
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            loop {
                match self.state()? {
                    VZVirtualMachineState::Stopped => return Ok(GuestExit::Lost),
                    VZVirtualMachineState::Error => {
                        return Err(failure(MicroVmStage::Boot, &self.session_id));
                    }
                    _ => tokio::time::sleep(POLL_INTERVAL).await,
                }
            }
        })
    }

    fn probe_liveness(&self) -> Result<bool> {
        Ok(matches!(self.state()?, VZVirtualMachineState::Running | VZVirtualMachineState::Paused))
    }

    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        if port != RELAY_PORT && port != EGRESS_PORT && port != super::backend::PREVIEW_PORT {
            return Err(refusal(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let pointer = self.machine;
        let session_id = self.session_id.clone();
        self.queue.exec_sync(move || {
            let vm = unsafe { &*(pointer as *const Retained<VZVirtualMachine>) };
            let sockets = unsafe { vm.socketDevices() };
            let socket = sockets
                .firstObject()
                .and_then(|value| value.downcast::<VZVirtioSocketDevice>().ok());
            match socket {
                Some(socket) => {
                    let callback_tx = tx.clone();
                    let callback_id = session_id.clone();
                    let block = RcBlock::new(
                        move |connection: *mut objc2_virtualization::VZVirtioSocketConnection,
                              error: *mut NSError| {
                            let result = if !error.is_null() || connection.is_null() {
                                Err(failure(MicroVmStage::Stream, &callback_id))
                            } else {
                                let fd = unsafe { (&*connection).fileDescriptor() };
                                if fd < 0 {
                                    Err(failure(MicroVmStage::Stream, &callback_id))
                                } else {
                                    let borrowed =
                                        unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
                                    rustix::io::dup(borrowed)
                                        .map(File::from)
                                        .map_err(|_| failure(MicroVmStage::Stream, &callback_id))
                                }
                            };
                            let _ = callback_tx.send(result);
                        },
                    );
                    unsafe { socket.connectToPort_completionHandler(port, &block) };
                }
                None => {
                    let _ = tx.send(Err(failure(MicroVmStage::Stream, &session_id)));
                }
            }
        });
        let file = rx
            .recv_timeout(VSOCK_CONNECT_TIMEOUT)
            .map_err(|_| failure(MicroVmStage::Stream, &self.session_id))??;
        let timeout =
            libc::timeval { tv_sec: VSOCK_READ_TIMEOUT.as_secs() as libc::time_t, tv_usec: 0 };
        let configured = unsafe {
            libc::setsockopt(
                file.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&timeout as *const libc::timeval).cast(),
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if configured != 0 {
            return Err(failure(MicroVmStage::Stream, &self.session_id));
        }
        Ok(Box::new(file))
    }
}

impl Drop for VzActor {
    fn drop(&mut self) {
        if self.state().ok() != Some(VZVirtualMachineState::Stopped) {
            let _ = self.stop(Duration::ZERO);
        }
        let pointer = self.machine;
        let _ = self.console_output.shutdown(std::net::Shutdown::Both);
        if self.state().ok() != Some(VZVirtualMachineState::Stopped) {
            std::mem::forget(self.queue.clone());
            if let Some(artifacts) = self.staged_artifacts.take() {
                std::mem::forget(artifacts);
            }
            if let Some(scratch) = self.staged_scratch.take() {
                std::mem::forget(scratch);
            }
            return;
        }
        self.queue.exec_sync(move || {
            drop(unsafe { Box::from_raw(pointer as *mut Retained<VZVirtualMachine>) });
        });
    }
}

pub(crate) fn stage_artifacts(plan: &DevicePlan) -> Result<(TempDir, StagedScratch, Vec<Device>)> {
    let stage = MicroVmStage::Artifact;
    let session_id = plan.session_id();
    let directory = tempfile::tempdir().map_err(|_| failure(stage, session_id))?;
    let (kernel, base, scratch) = plan.artifact_files();
    let (kernel_digest, base_digest) = plan.artifact_digests();
    let (kernel_bytes, base_bytes) = plan.artifact_sizes();
    let kernel_path = directory.path().join(KERNEL_NAME);
    let base_path = directory.path().join(BASE_DISK_NAME);
    stage_file(kernel, &kernel_path, kernel_digest, kernel_bytes, session_id)?;
    stage_file(base, &base_path, base_digest, base_bytes, session_id)?;
    let original_scratch_path = plan
        .devices()
        .iter()
        .find_map(|device| match device {
            Device::ScratchDisk { path, .. } => Some(path.as_path()),
            _ => None,
        })
        .ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    let scratch_directory = StagedScratch::create(original_scratch_path, scratch)?;
    let scratch_path = scratch_directory.path().join(STAGED_SCRATCH_FILE_NAME);
    let mut devices = plan.devices().to_vec();
    for device in &mut devices {
        match device {
            Device::Kernel { path } => *path = kernel_path.clone(),
            Device::BaseDisk { path, .. } => *path = base_path.clone(),
            Device::ScratchDisk { path, .. } => *path = scratch_path.clone(),
            _ => {}
        }
    }
    for (index, file) in plan.layer_files().iter().enumerate() {
        let target = directory.path().join(format!("layer-{index}.squashfs"));
        let digest = *plan
            .layer_digests()
            .get(index)
            .ok_or_else(|| failure(MicroVmStage::Artifact, session_id))?;
        let bytes = *plan
            .layer_sizes()
            .get(index)
            .ok_or_else(|| failure(MicroVmStage::Artifact, session_id))?;
        stage_file(file, &target, digest, bytes, session_id)?;
        let layer = devices
            .iter_mut()
            .filter_map(|device| match device {
                Device::LayerDisk { path, .. } => Some(path),
                _ => None,
            })
            .nth(index)
            .ok_or_else(|| failure(MicroVmStage::Artifact, session_id))?;
        *layer = target;
    }
    Ok((directory, scratch_directory, devices))
}

fn stage_file(
    original: &File,
    target: &Path,
    digest: [u8; SHA256_BYTES],
    bytes: u64,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    let mut source = original.try_clone().map_err(|_| failure(stage, session_id))?;
    source.seek(SeekFrom::Start(0)).map_err(|_| failure(stage, session_id))?;
    let mut output = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|_| failure(stage, session_id))?;
    let bound =
        bytes.checked_add(1).ok_or_else(|| refusal(stage, MicroVmRefusal::InvalidGuestDigest))?;
    let copied = std::io::copy(&mut source.take(bound), &mut output)
        .map_err(|_| failure(stage, session_id))?;
    if copied != bytes {
        return Err(refusal(stage, MicroVmRefusal::InvalidGuestDigest));
    }
    output.seek(SeekFrom::Start(0)).map_err(|_| failure(stage, session_id))?;
    verify_digest(&mut output, digest, bytes)?;
    output.flush().map_err(|_| failure(stage, session_id))?;
    Ok(())
}

fn configure(
    devices: &[Device],
    vcpus: u8,
    memory_bytes: u64,
    session_id: &MicroVmSessionId,
) -> Result<(Retained<VZVirtualMachineConfiguration>, UnixStream, UnixStream)> {
    let config = unsafe { VZVirtualMachineConfiguration::new() };
    unsafe {
        config.setPlatform(&VZGenericPlatformConfiguration::new());
        config.setCPUCount(vcpus.into());
        config.setMemorySize(memory_bytes);
    }
    let mut blocks = Vec::new();
    let mut shares = Vec::new();
    let mut sockets = Vec::new();
    let mut serial = Vec::new();
    let mut console_pipe = None;
    for device in devices {
        match device {
            Device::Kernel { path } => {
                let url = file_url(path, session_id)?;
                let boot = unsafe {
                    VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &url)
                };
                unsafe {
                    boot.setCommandLine(&NSString::from_str(KERNEL_COMMAND_LINE));
                    config.setBootLoader(Some(&boot));
                }
            }
            Device::BaseDisk { path, read_only }
            | Device::ScratchDisk { path, read_only }
            | Device::LayerDisk { path, read_only } => {
                let url = file_url(path, session_id)?;
                let attachment = unsafe {
                    VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                        VZDiskImageStorageDeviceAttachment::alloc(),
                        &url,
                        *read_only,
                    )
                }
                .map_err(|_| failure(MicroVmStage::Mount, session_id))?;
                let block = unsafe {
                    VZVirtioBlockDeviceConfiguration::initWithAttachment(
                        VZVirtioBlockDeviceConfiguration::alloc(),
                        &attachment,
                    )
                };
                blocks.push(block);
            }
            Device::Share { host_path, guest_tag, read_only } => {
                let url = file_url(host_path, session_id)?;
                let directory = unsafe {
                    VZSharedDirectory::initWithURL_readOnly(
                        VZSharedDirectory::alloc(),
                        &url,
                        *read_only,
                    )
                };
                let share = unsafe {
                    VZSingleDirectoryShare::initWithDirectory(
                        VZSingleDirectoryShare::alloc(),
                        &directory,
                    )
                };
                let fs = unsafe {
                    VZVirtioFileSystemDeviceConfiguration::initWithTag(
                        VZVirtioFileSystemDeviceConfiguration::alloc(),
                        &NSString::from_str(guest_tag),
                    )
                };
                unsafe {
                    fs.setShare(Some(&share));
                }
                shares.push(fs);
            }
            Device::Vsock { .. } => {
                sockets.push(unsafe { VZVirtioSocketDeviceConfiguration::new() })
            }
            Device::Console => {
                let (guest_input, guest_output) =
                    UnixStream::pair().map_err(|_| failure(MicroVmStage::Mount, session_id))?;
                let output_handle = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
                    NSFileHandle::alloc(),
                    guest_output.as_raw_fd(),
                    false,
                );
                let attachment = unsafe {
                    VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                    VZFileHandleSerialPortAttachment::alloc(), None, Some(&output_handle),
                )
                };
                let port = unsafe { VZVirtioConsoleDeviceSerialPortConfiguration::new() };
                unsafe {
                    port.setAttachment(Some(&attachment));
                }
                serial.push(port);
                console_pipe = Some((guest_input, guest_output));
            }
        }
    }
    if !(2..=5).contains(&blocks.len())
        || shares.len() != 1
        || sockets.len() != 1
        || serial.len() != 1
    {
        return Err(failure(MicroVmStage::Mount, session_id));
    }
    unsafe {
        let block_refs: Vec<&VZStorageDeviceConfiguration> =
            blocks.iter().map(|block| block.as_super()).collect();
        config.setStorageDevices(&NSArray::<VZStorageDeviceConfiguration>::from_slice(&block_refs));
        config.setDirectorySharingDevices(
            &NSArray::<VZDirectorySharingDeviceConfiguration>::from_slice(&[&shares[0]]),
        );
        config
            .setSocketDevices(&NSArray::<VZSocketDeviceConfiguration>::from_slice(&[&sockets[0]]));
        config.setSerialPorts(&NSArray::<VZSerialPortConfiguration>::from_slice(&[&serial[0]]));
        let entropy = VZVirtioEntropyDeviceConfiguration::new();
        config.setEntropyDevices(&NSArray::<VZEntropyDeviceConfiguration>::from_slice(&[&entropy]));
        config.setNetworkDevices(&NSArray::<VZNetworkDeviceConfiguration>::from_slice(&[]));
    }
    unsafe { config.validateWithError() }.map_err(|error| {
        if error.localizedDescription().to_string().to_ascii_lowercase().contains("entitlement") {
            refusal(MicroVmStage::Boot, MicroVmRefusal::MissingEntitlement)
        } else {
            failure(MicroVmStage::Boot, session_id)
        }
    })?;
    let (console_input, console_output) =
        console_pipe.ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    Ok((config, console_input, console_output))
}

fn file_url(path: &Path, session_id: &MicroVmSessionId) -> Result<Retained<NSURL>> {
    let value = path.to_str().ok_or_else(|| failure(MicroVmStage::Mount, session_id))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(value)))
}

fn failure(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone() }
}

fn refusal(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}
