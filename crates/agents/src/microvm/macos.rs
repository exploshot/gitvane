use std::{
    fs::File,
    io::Read,
    os::fd::AsRawFd,
    os::unix::net::UnixStream,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{NSArray, NSError, NSFileHandle, NSString, NSURL};
use objc2_virtualization::{
    VZDiskImageStorageDeviceAttachment, VZFileHandleSerialPortAttachment,
    VZGenericPlatformConfiguration, VZLinuxBootLoader, VZNetworkDeviceConfiguration,
    VZSerialPortConfiguration, VZSharedDirectory, VZSingleDirectoryShare,
    VZSocketDeviceConfiguration, VZStorageDeviceConfiguration, VZVirtioBlockDeviceConfiguration,
    VZVirtioConsoleDeviceSerialPortConfiguration, VZVirtioFileSystemDeviceConfiguration,
    VZVirtioSocketDevice, VZVirtioSocketDeviceConfiguration, VZVirtualMachine,
    VZVirtualMachineConfiguration, VZVirtualMachineState,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::GuestExit;

use super::backend::{BackendDriver, BackendHandle, Device, DevicePlan, GuestExitFuture, VmStream};

const QUEUE_LABEL: &str = "com.gitvane.microvm";
const KERNEL_COMMAND_LINE: &str = "console=hvc0 root=/dev/vda ro";
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const BOOT_TIMEOUT: Duration = Duration::from_secs(30);
const FORCED_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const VSOCK_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct VzActor {
    queue: DispatchRetained<DispatchQueue>,
    machine: usize,
    session_id: MicroVmSessionId,
    console_output: UnixStream,
}

impl VzActor {
    pub fn start(plan: &DevicePlan) -> Result<BackendHandle> {
        let queue = DispatchQueue::new(QUEUE_LABEL, None);
        let devices = plan.devices().to_vec();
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
        let _ = std::thread::spawn(move || {
            let mut bytes = [0_u8; 4096];
            while let Ok(count) = console_input.read(&mut bytes) {
                if count == 0 {
                    break;
                }
            }
        });
        let actor =
            Self { queue, machine: pointer, session_id: session_id.clone(), console_output };
        let start_result = start_rx
            .recv_timeout(BOOT_TIMEOUT)
            .map_err(|_| failure(MicroVmStage::Boot, &session_id))?;
        if let Some(description) = start_result {
            if description.to_ascii_lowercase().contains("entitlement") {
                return Err(refusal(MicroVmStage::Boot, MicroVmRefusal::MissingEntitlement));
            }
            return Err(failure(MicroVmStage::Boot, &session_id));
        }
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
            Ok(true) => Ok(GuestExit::Lost),
            Ok(false) | Err(_) => Err(failure(MicroVmStage::Stop, &self.session_id)),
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

    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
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
                                let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
                                rustix::io::dup(borrowed)
                                    .map(File::from)
                                    .map_err(|_| failure(MicroVmStage::Stream, &callback_id))
                            };
                            let _ = callback_tx.send(result);
                        },
                    );
                    unsafe { socket.connectToPort_completionHandler(port, &block) };
                }
                Err(error) => {
                    let _ = tx.send(Err(error));
                }
            }
        });
        let file = rx
            .recv_timeout(VSOCK_CONNECT_TIMEOUT)
            .map_err(|_| failure(MicroVmStage::Stream, &self.session_id))??;
        Ok(Box::new(file))
    }
}

impl Drop for VzActor {
    fn drop(&mut self) {
        let pointer = self.machine;
        let _ = self.console_output.shutdown(std::net::Shutdown::Both);
        self.queue.exec_sync(move || {
            drop(unsafe { Box::from_raw(pointer as *mut Retained<VZVirtualMachine>) });
        });
    }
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
            Device::BaseDisk { path, read_only } | Device::ScratchDisk { path, read_only } => {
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
            Device::Share { host_path, guest_tag } => {
                let url = file_url(host_path, session_id)?;
                let directory = unsafe {
                    VZSharedDirectory::initWithURL_readOnly(VZSharedDirectory::alloc(), &url, false)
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
    if blocks.len() != 2 || shares.len() != 1 || sockets.len() != 1 || serial.len() != 1 {
        return Err(failure(MicroVmStage::Mount, session_id));
    }
    unsafe {
        config.setStorageDevices(&NSArray::<VZStorageDeviceConfiguration>::from_slice(&[
            &blocks[0], &blocks[1],
        ]));
        config.setDirectorySharingDevices(&NSArray::from_slice(&[&shares[0]]));
        config
            .setSocketDevices(&NSArray::<VZSocketDeviceConfiguration>::from_slice(&[&sockets[0]]));
        config.setSerialPorts(&NSArray::<VZSerialPortConfiguration>::from_slice(&[&serial[0]]));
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
