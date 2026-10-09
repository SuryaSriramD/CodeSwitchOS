/* Synchronous Rust-test-owned launcher only. Never changes the caller's Mach
 * registered/special ports and exposes no process/port identity to Rust. */
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CS_PROBE_WAIT_MS 3000
#define CS_PROBE_OUTER_MS (3 * CS_PROBE_WAIT_MS)
static uint64_t now_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0 || now.tv_sec < 0) return 0;
    return (uint64_t)now.tv_sec * 1000U + (uint64_t)now.tv_nsec / 1000000U;
}
/* WNOWAIT keeps the exact successfully spawned leader allocated. ECHILD is
 * sticky and must never authorize another signal to its numeric group. */
static int owned_exit(pid_t *owned, siginfo_t *info) {
    if (*owned <= 0) return -1;
    *info = (siginfo_t){0};
    if (waitid(P_PID, (id_t)*owned, info, WEXITED | WNOHANG | WNOWAIT) != 0) {
        if (errno == ECHILD) *owned = -1;
        return errno == EINTR ? -2 : -1;
    }
    if (info->si_pid == 0) return 0;
    return info->si_pid == *owned ? 1 : -1;
}
static int reap(pid_t *owned, int *status) {
    uint64_t start = now_ms();
    while (*owned > 0 && start != 0 && now_ms() - start < CS_PROBE_WAIT_MS) {
        pid_t got = waitpid(*owned, status, WNOHANG);
        if (got == *owned) { *owned = -1; return 1; }
        if (got < 0 && errno != EINTR) {
            if (errno == ECHILD) *owned = -1;
            return 0;
        }
        struct timespec delay = {0, 1000000};
        nanosleep(&delay, NULL);
    }
    return 0;
}
static int stop_group(pid_t *owned) {
    siginfo_t info;
    if (owned_exit(owned, &info) < 0) return 0;
    int signalled = kill(-*owned, SIGKILL) == 0 || errno == ESRCH;
    int status = 0;
    return reap(owned, &status) && signalled;
}

int codeswitch_fileport_probe_parent(const char *executable, int mode) {
    if (executable == NULL || executable[0] != '/' || mode < 0 || mode > 2) return 60;
    posix_spawnattr_t attributes;
    posix_spawn_file_actions_t actions;
    if (posix_spawnattr_init(&attributes) != 0) return 61;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        posix_spawnattr_destroy(&attributes); return 62;
    }
    int error = posix_spawnattr_setflags(&attributes,
        POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETPGROUP);
    if (!error) error = posix_spawnattr_setpgroup(&attributes, 0);
    for (int fd = 0; fd < 3 && !error; fd++)
        error = posix_spawn_file_actions_addopen(&actions, fd, "/dev/null", O_RDWR, 0);
    char selected[] = {(char)('0' + mode), '\0'};
    char *argv[] = {(char *)executable, selected, NULL};
    char *environment[] = {NULL};
    pid_t child = -1;
    if (!error) error = posix_spawn(&child, executable, &actions, &attributes, argv, environment);
    posix_spawn_file_actions_destroy(&actions);
    posix_spawnattr_destroy(&attributes);
    if (error) return 63;

    uint64_t start = now_ms();
    int result = 64;
    while (start != 0 && now_ms() - start < CS_PROBE_OUTER_MS) {
        siginfo_t info;
        int observed = owned_exit(&child, &info);
        if (observed == -1) { result = 65; break; }
        if (observed == -2) continue;
        if (observed > 0) {
            if (info.si_code == CLD_EXITED && info.si_status == 0) {
                // The fixed fixture's sole child has already been killed and
                // reaped on every successful branch; no descendant is inferred
                // settled from an arbitrary process's exit code.
                int status = 0;
                if (reap(&child, &status) && WIFEXITED(status) && WEXITSTATUS(status) == 0)
                    return 0;
                result = 66;
                break;
            }
            result = info.si_code == CLD_EXITED && info.si_status > 0 && info.si_status < 60
                ? info.si_status : 67;
            break;
        }
        struct timespec delay = {0, 1000000};
        nanosleep(&delay, NULL);
    }
    // Unexpected exit/timeout stays failure. Clean the retained original group
    // before reaping the leader, and never signal a lost/reaped numeric PID.
    if (child > 0 && !stop_group(&child)) return 68;
    return result;
}
