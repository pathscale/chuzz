#include <libproc.h>
#include <mach/mach_time.h>
#include <stdint.h>
#include <sys/proc_info.h>
#include <sys/resource.h>

// proc_listpids returns bytes. Include renderer, GPU, and utility children.
static int snapshot_rows(int root, uint64_t *out, int capacity, int width) {
    mach_timebase_info_data_t timebase;
    if (width == 4 && mach_timebase_info(&timebase) != KERN_SUCCESS) return -1;
    int ids[512] = {root}, length = 1, count = 0;
    for (int i = 0; i < length; i++) {
        int children[512];
        int bytes = proc_listpids(PROC_PPID_ONLY, ids[i], children, sizeof(children));
        if (bytes >= (int)sizeof(children)) return -1;
        for (int j = 0; j < bytes / (int)sizeof(int); j++) {
            if (length == 512) return -1;
            ids[length++] = children[j];
        }
        struct rusage_info_v4 usage = {0};
        if (proc_pid_rusage(ids[i], RUSAGE_INFO_V4, (rusage_info_t *)&usage)) continue;
        if (count == capacity) return -1;
        out[count * width] = ids[i];
        out[count * width + 1] = usage.ri_instructions;
        out[count * width + 2] = usage.ri_phys_footprint;
        if (width == 4) {
            __uint128_t ticks = (__uint128_t)usage.ri_user_time + usage.ri_system_time;
            out[count * width + 3] = ticks * timebase.numer / timebase.denom;
        }
        count++;
    }
    return count;
}

int snapshot(int root, uint64_t *out, int capacity) {
    return snapshot_rows(root, out, capacity, 3);
}

int snapshot_with_cpu(int root, uint64_t *out, int capacity) {
    return snapshot_rows(root, out, capacity, 4);
}
