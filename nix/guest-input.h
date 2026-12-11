#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <unistd.h>

#define INPUT_WRITE_CHUNK_BYTES 4096

static int configure_input_nonblocking(int fd)
{
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0) {
        return -1;
    }
    return fcntl(fd, F_SETFL, flags | O_NONBLOCK);
}

static int write_input_chunk(int fd, const uint8_t *bytes, uint32_t length,
    uint32_t *offset)
{
    uint32_t remaining = length - *offset;
    size_t chunk = remaining < INPUT_WRITE_CHUNK_BYTES
        ? remaining : INPUT_WRITE_CHUNK_BYTES;
    ssize_t count = write(fd, bytes + *offset, chunk);
    if (count > 0) {
        *offset += (uint32_t)count;
        return 0;
    }
    if (count < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) {
        return 0;
    }
    if (count < 0 && errno == EPIPE) {
        return 1;
    }
    return -1;
}
