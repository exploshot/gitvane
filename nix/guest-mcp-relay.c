#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <unistd.h>
#include <linux/vm_sockets.h>

#define RELAY_BUFFER_SIZE 16384

static int copy_bytes(int source, int destination)
{
    char buffer[RELAY_BUFFER_SIZE];
    ssize_t received;
    do {
        received = read(source, buffer, sizeof(buffer));
    } while (received < 0 && errno == EINTR);
    if (received <= 0) {
        return (int)received;
    }
    for (ssize_t offset = 0; offset < received;) {
        ssize_t sent = write(destination, buffer + offset, (size_t)(received - offset));
        if (sent < 0 && errno == EINTR) {
            continue;
        }
        if (sent <= 0) {
            return -1;
        }
        offset += sent;
    }
    return 1;
}

int main(int argc, char **argv)
{
    if (argc != 2 || argv[1][0] == '-' || argv[1][0] == '\0') {
        return 2;
    }
    char *end;
    errno = 0;
    unsigned long port = strtoul(argv[1], &end, 10);
    if (errno != 0 || *end != '\0' || port == 0 || port > UINT32_MAX) {
        return 2;
    }
    int channel = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (channel < 0) {
        return 1;
    }
    struct sockaddr_vm address = {
        .svm_family = AF_VSOCK,
        .svm_cid = VMADDR_CID_HOST,
        .svm_port = (uint32_t)port,
    };
    if (connect(channel, (struct sockaddr *)&address, sizeof(address)) != 0) {
        close(channel);
        return 1;
    }
    int input_open = 1;
    for (;;) {
        struct pollfd streams[2] = {
            { .fd = STDIN_FILENO, .events = input_open ? POLLIN : 0 },
            { .fd = channel, .events = POLLIN },
        };
        int ready;
        do {
            ready = poll(streams, 2, -1);
        } while (ready < 0 && errno == EINTR);
        if (ready < 0) {
            close(channel);
            return 1;
        }
        if (streams[0].revents & (POLLERR | POLLNVAL)) {
            close(channel);
            return 1;
        }
        if (input_open && (streams[0].revents & (POLLIN | POLLHUP))) {
            int result = copy_bytes(STDIN_FILENO, channel);
            if (result < 0) {
                close(channel);
                return 1;
            }
            if (result == 0) {
                input_open = 0;
                shutdown(channel, SHUT_WR);
            }
        }
        if (streams[1].revents & (POLLIN | POLLHUP)) {
            int result = copy_bytes(channel, STDOUT_FILENO);
            if (result <= 0) {
                close(channel);
                return result < 0;
            }
        }
        if (streams[1].revents & (POLLERR | POLLNVAL)) {
            close(channel);
            return 1;
        }
    }
}
