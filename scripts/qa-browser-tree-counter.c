#include <libproc.h>
#include <stdint.h>
#include <sys/proc_info.h>
#include <sys/resource.h>

// proc_listpids returns bytes. Include renderer, GPU, and utility children.
int snapshot(int root, uint64_t *out, int capacity) {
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
        out[count * 3] = ids[i];
        out[count * 3 + 1] = usage.ri_instructions;
        out[count * 3 + 2] = usage.ri_phys_footprint;
        count++;
    }
    return count;
}
