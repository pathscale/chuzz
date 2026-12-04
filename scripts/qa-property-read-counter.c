#include <libproc.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>

/* Read the child browser's hardware counter without starting a profiler. */
int main(int argc, char **argv) {
    struct rusage_info_v4 usage = {0};
    if (argc != 2 || proc_pid_rusage(atoi(argv[1]), RUSAGE_INFO_V4,
                                    (rusage_info_t *)&usage) || !usage.ri_instructions) {
        return 1;
    }
    printf("%llu\n", (unsigned long long)usage.ri_instructions);
    return 0;
}
