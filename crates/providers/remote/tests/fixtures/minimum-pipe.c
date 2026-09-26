#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sys/syscall.h>
#include <unistd.h>

enum { MINIMUM_PIPE_CAPACITY_BYTES = 4096 };

int pipe2(int descriptors[2], int flags) {
    if (syscall(SYS_pipe2, descriptors, flags) != 0) {
        return -1;
    }
    if (fcntl(descriptors[1], F_SETPIPE_SZ, MINIMUM_PIPE_CAPACITY_BYTES) < 0) {
        int saved_errno = errno;
        close(descriptors[0]);
        close(descriptors[1]);
        errno = saved_errno;
        return -1;
    }
    return 0;
}

int pipe(int descriptors[2]) {
    return pipe2(descriptors, 0);
}
