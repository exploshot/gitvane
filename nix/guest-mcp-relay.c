#include <errno.h>
#include <limits.h>
#include <stddef.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#define RELAY_BUFFER_SIZE 16384

static int read_all(int channel, void *buffer, size_t length)
{
    uint8_t *bytes = buffer;
    for (size_t offset = 0; offset < length;) {
        ssize_t received = read(channel, bytes + offset, length - offset);
        if (received < 0 && errno == EINTR) { continue; }
        if (received <= 0) { return -1; }
        offset += (size_t)received;
    }
    return 0;
}

static int send_all(int channel, const void *buffer, size_t length)
{
    const uint8_t *bytes = buffer;
    for (size_t offset = 0; offset < length;) {
        ssize_t sent = write(channel, bytes + offset, length - offset);
        if (sent < 0 && errno == EINTR) { continue; }
        if (sent <= 0) { return -1; }
        offset += (size_t)sent;
    }
    return 0;
}

static int send_hello(int channel)
{
    uint8_t prefix[4];
    if (read_all(channel, prefix, sizeof(prefix)) != 0) { return -1; }
    uint32_t length = ((uint32_t)prefix[0] << 24)
        | ((uint32_t)prefix[1] << 16) | ((uint32_t)prefix[2] << 8) | prefix[3];
    if (length == 0 || length > MCP_HELLO_MAX_BYTES) { return -1; }
    char hello[MCP_HELLO_MAX_BYTES + 1];
    if (read_all(channel, hello, length) != 0
        || hello[0] != '{' || hello[length - 1] != '}'
        || memchr(hello, '\n', length) != NULL
        || memchr(hello, '\0', length) != NULL) { return -1; }
    hello[length] = '\n';
    return send_all(channel, hello, length + 1);
}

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
    const char notice[] =
        "{\"jsonrpc\":\"2.0\",\"method\":\"" INBOX_DOORBELL_METHOD "\"}\n";
    for (size_t offset = 0; offset < sizeof(notice) - 1;) {
        ssize_t sent = write(STDOUT_FILENO, notice + offset, sizeof(notice) - 1 - offset);
        if (sent < 0 && errno == EINTR) { continue; }
        if (sent <= 0) { return -1; }
        offset += (size_t)sent;
    }
    return 0;
}

int main(int argc, char **argv)
{
    (void)argv;
    if (argc != 1) { return 2; }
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
    const char *channel_text = getenv(MCP_RELAY_FD_ENV);
    char *end = NULL;
    errno = 0;
    long number = channel_text != NULL ? strtol(channel_text, &end, 10) : -1;
    int channel = number >= 0 && number <= INT_MAX && errno == 0
        && end != NULL && *end == '\0' ? (int)number : -1;
    int type = 0;
    socklen_t type_length = sizeof(type);
    if (channel < 0 || getsockopt(channel, SOL_SOCKET, SO_TYPE,
            &type, &type_length) != 0 || type_length != sizeof(type)
        || type != SOCK_STREAM || send_hello(channel) != 0) {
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
