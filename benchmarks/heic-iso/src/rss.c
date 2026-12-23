// SPDX-License-Identifier: LGPL-3.0-or-later
// Run one fresh executable. Fork here, after the Python driver has been
// replaced, so the child's initial RSS excludes the driver and its buffers.
#define _DEFAULT_SOURCE
#include <errno.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc < 2) return 2;
    pid_t pid = fork();
    if (pid < 0) return 3;
    if (!pid) {
        execv(argv[1], argv + 1);
        _exit(127);
    }
    int status;
    struct rusage usage;
    while (wait4(pid, &status, 0, &usage) < 0) {
        if (errno != EINTR) return 4;
    }
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        fprintf(stderr, "decode failed (wait status %d)\n", status);
        return 5;
    }
    fprintf(stderr, "peak_kib %ld\n", usage.ru_maxrss);
    return 0;
}
