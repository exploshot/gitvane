#include <errno.h>
#include <inttypes.h>
#include <stddef.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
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

static int send_inbox_notice(int doorbell)
{
    uint8_t bytes[INBOX_REVISION_BYTES + 1];
    ssize_t received = recv(doorbell, bytes, sizeof(bytes), 0);
    if (received != INBOX_REVISION_BYTES) { return -1; }
    uint64_t revision = 0;
    for (size_t index = 0; index < INBOX_REVISION_BYTES; index++) {
        revision = (revision << INBOX_BITS_PER_BYTE) | bytes[index];
    }
    if (revision == 0) { return -1; }
    char notice[INBOX_NOTIFICATION_MAX_BYTES];
    int length = snprintf(notice, sizeof(notice),
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\","
        "\"params\":{\"level\":\"info\",\"data\":\"%s\","
        "\"_meta\":{\"revision\":%" PRIu64 "}}}\n",
        INBOX_DOORBELL_NOTICE, revision);
    if (length <= 0 || (size_t)length >= sizeof(notice)) { return -1; }
    for (size_t offset = 0; offset < (size_t)length;) {
        ssize_t sent = write(STDOUT_FILENO, notice + offset, (size_t)length - offset);
        if (sent < 0 && errno == EINTR) { continue; }
        if (sent <= 0) { return -1; }
        offset += (size_t)sent;
    }
    return 0;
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
    int doorbell = socket(AF_UNIX, SOCK_DGRAM, 0);
    if (doorbell < 0) { return 1; }
    struct sockaddr_un inbox_address = { .sun_family = AF_UNIX };
    inbox_address.sun_path[0] = '\0';
    memcpy(inbox_address.sun_path + 1, INBOX_SOCKET_NAME,
        sizeof(INBOX_SOCKET_NAME) - 1);
    socklen_t inbox_length = (socklen_t)(offsetof(struct sockaddr_un, sun_path)
        + sizeof(INBOX_SOCKET_NAME));
    if (bind(doorbell, (struct sockaddr *)&inbox_address, inbox_length) != 0) {
        close(doorbell);
        return 1;
    }
    int channel = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (channel < 0) {
        close(doorbell);
        return 1;
    }
    struct sockaddr_vm address = {
        .svm_family = AF_VSOCK,
        .svm_cid = VMADDR_CID_HOST,
        .svm_port = (uint32_t)port,
    };
    if (connect(channel, (struct sockaddr *)&address, sizeof(address)) != 0) {
        close(channel);
        close(doorbell);
        return 1;
    }
    int input_open = 1;
    for (;;) {
        struct pollfd streams[3] = {
            { .fd = STDIN_FILENO, .events = input_open ? POLLIN : 0 },
            { .fd = channel, .events = POLLIN },
            { .fd = doorbell, .events = POLLIN },
        };
        int ready;
        do {
            ready = poll(streams, 3, -1);
        } while (ready < 0 && errno == EINTR);
        if (ready < 0) {
            close(channel);
            close(doorbell);
            return 1;
        }
        if (streams[0].revents & (POLLERR | POLLNVAL)) {
            close(channel);
            close(doorbell);
            return 1;
        }
        if (input_open && (streams[0].revents & (POLLIN | POLLHUP))) {
            int result = copy_bytes(STDIN_FILENO, channel);
            if (result < 0) {
                close(channel);
                close(doorbell);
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
                close(doorbell);
                return result < 0;
            }
        }
        if (streams[1].revents & (POLLERR | POLLNVAL)) {
            close(channel);
            close(doorbell);
            return 1;
        }
        if (streams[2].revents & POLLIN && send_inbox_notice(doorbell) != 0) {
            close(channel);
            close(doorbell);
            return 1;
        }
        if (streams[2].revents & (POLLERR | POLLHUP | POLLNVAL)) {
            close(channel);
            close(doorbell);
            return 1;
        }
    }
}
