#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#include <linux/vm_sockets.h>

#define PREVIEW_PORT 1027
#define MAX_CONNECTIONS 16
#define MAX_BYTES 8388608
#define CHUNK_BYTES 16384
#define IO_TIMEOUT_MS 5000
#define TIMEOUT_SECONDS 5

static int copy_connection(int guest)
{
    struct timeval timeout = { .tv_sec = TIMEOUT_SECONDS, .tv_usec = 0 };
    if (setsockopt(guest, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) != 0
        || setsockopt(guest, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) != 0) {
        return 1;
    }
    uint8_t port_bytes[2];
    struct pollfd request = { .fd = guest, .events = POLLIN };
    if (poll(&request, 1, IO_TIMEOUT_MS) <= 0
        || recv(guest, port_bytes, sizeof(port_bytes), MSG_WAITALL) != sizeof(port_bytes)) {
        return 1;
    }
    uint16_t port = (uint16_t)(((uint16_t)port_bytes[0] << 8) | port_bytes[1]);
    if (port == 0) { return 1; }
    int app = socket(AF_INET, SOCK_STREAM, 0);
    if (app < 0) { return 1; }
    if (setsockopt(app, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) != 0
        || setsockopt(app, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) != 0) {
        close(app);
        return 1;
    }
    struct sockaddr_in address = {
        .sin_family = AF_INET,
        .sin_port = htons(port),
        .sin_addr.s_addr = htonl(INADDR_LOOPBACK)
    };
    if (connect(app, (struct sockaddr *)&address, sizeof(address)) != 0) {
        close(app);
        return 1;
    }
    struct pollfd streams[2] = {
        { .fd = guest, .events = POLLIN },
        { .fd = app, .events = POLLIN }
    };
    uint8_t bytes[CHUNK_BYTES];
    size_t transferred = 0;
    for (;;) {
        int ready = poll(streams, 2, IO_TIMEOUT_MS);
        if (ready <= 0) { break; }
        int failed = 0;
        for (int index = 0; index < 2; index++) {
            if (streams[index].revents & (POLLERR | POLLHUP | POLLNVAL)
                && !(streams[index].revents & POLLIN)) { failed = 1; break; }
            if (!(streams[index].revents & POLLIN)) { continue; }
            ssize_t count = recv(streams[index].fd, bytes, sizeof(bytes), 0);
            if (count <= 0 || transferred > MAX_BYTES - (size_t)count) { failed = 1; break; }
            transferred += (size_t)count;
            int destination = streams[1 - index].fd;
            size_t offset = 0;
            while (offset < (size_t)count) {
                ssize_t written = send(destination, bytes + offset, (size_t)count - offset, MSG_NOSIGNAL);
                if (written <= 0) { failed = 1; break; }
                offset += (size_t)written;
            }
            if (failed) { break; }
        }
        if (failed) { break; }
    }
    close(app);
    return 0;
}

int main(void)
{
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR) { return 1; }
    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (listener < 0) { return 1; }
    struct sockaddr_vm address = {
        .svm_family = AF_VSOCK,
        .svm_cid = VMADDR_CID_ANY,
        .svm_port = PREVIEW_PORT
    };
    if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0
        || listen(listener, MAX_CONNECTIONS) != 0) {
        close(listener);
        return 1;
    }
    int active = 0;
    for (;;) {
        while (waitpid(-1, NULL, WNOHANG) > 0) { active--; }
        struct pollfd incoming = { .fd = listener, .events = POLLIN };
        int ready = poll(&incoming, 1, IO_TIMEOUT_MS);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0 || incoming.revents & (POLLERR | POLLHUP | POLLNVAL)) { break; }
        if (!(incoming.revents & POLLIN)) { continue; }
        int channel = accept(listener, NULL, NULL);
        if (channel < 0 && errno == EINTR) { continue; }
        if (channel < 0) { break; }
        if (active < MAX_CONNECTIONS) {
            pid_t child = fork();
            if (child == 0) {
                close(listener);
                int outcome = copy_connection(channel);
                close(channel);
                _exit(outcome);
            }
            if (child > 0) { active++; }
        }
        close(channel);
    }
    close(listener);
    return 1;
}
