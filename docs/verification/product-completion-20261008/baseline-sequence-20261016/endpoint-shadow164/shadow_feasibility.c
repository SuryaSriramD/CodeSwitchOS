/* BASE-03 feasibility only. One process, one fixed socket topology, no retries.
 * No connect/send/accept, child, fileport, alias, credential or production work.
 * A pass establishes only this occupied/released bind matrix on this host.
 */
#if !defined(__APPLE__)
#error This diagnostic is for the reviewed macOS socket contract only.
#endif
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <inttypes.h>
#include <libproc.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define INTERFACE_LIMIT 1024U
#define BUDGET_MS 3000U
static char first_failure[160];
static int first_errno, first_result, report_failed, cleanup_unknown;
static unsigned occupied_passed, released_passed;
static uint64_t started_ms;

static int observe_details(const char *scope, const char *operation, int result,
                           int error, int expected, int has_option,
                           int option_value, socklen_t option_size) {
    char stage[160];
    int length = snprintf(stage, sizeof(stage), "%s.%s", scope, operation);
    if (length < 0 || (size_t)length >= sizeof(stage)) {
        report_failed = 1;
        return 0;
    }
    if (!expected && first_failure[0] == '\0') {
        memcpy(first_failure, stage, (size_t)length + 1);
        first_errno = error;
        first_result = result;
    }
    int printed;
    if (has_option)
        printed = printf("{\"event\":\"observation\",\"stage\":\"%s\",\"result\":%d,"
                         "\"errno\":%d,\"expected\":%s,\"optionValue\":%d,"
                         "\"optionSize\":%" PRIuMAX "}\n", stage, result, error,
                         expected ? "true" : "false", option_value, (uintmax_t)option_size);
    else
        printed = printf("{\"event\":\"observation\",\"stage\":\"%s\",\"result\":%d,"
                         "\"errno\":%d,\"expected\":%s}\n", stage, result, error,
                         expected ? "true" : "false");
    if (printed < 0 || fflush(stdout) != 0) report_failed = 1;
    return expected && !report_failed;
}

static int observe(const char *scope, const char *operation, int result,
                   int error, int expected) {
    return observe_details(scope, operation, result, error, expected, 0, 0, 0);
}

static int within_budget(const char *scope) {
    struct timespec now;
    errno = 0;
    int result = clock_gettime(CLOCK_MONOTONIC, &now);
    int error = errno;
    if (result != 0 || now.tv_sec < 0)
        return observe(scope, "clock", result, error, 0);
    uint64_t ms = (uint64_t)now.tv_sec * 1000U + (uint64_t)now.tv_nsec / 1000000U;
    if (ms < started_ms || ms - started_ms >= BUDGET_MS)
        return observe(scope, "deadline", 0, 0, 0);
    return 1;
}

/* Same bounded traversal and last eligible address choice as the old fixture.
 * No IFF_UP restriction, guessed interface, substitute address or host change.
 */
static int assigned_ipv4(uint32_t *address) {
    struct ifaddrs *head = NULL;
    errno = 0;
    int result = getifaddrs(&head), error = errno;
    if (!observe("address", "getifaddrs", result, error, result == 0)) return 0;
    int found = 0;
    unsigned count = 0;
    for (struct ifaddrs *entry = head; entry != NULL; entry = entry->ifa_next) {
        if (++count > INTERFACE_LIMIT) { found = 0; break; }
        if (entry->ifa_addr == NULL || entry->ifa_addr->sa_family != AF_INET) continue;
        const struct sockaddr_in *value = (const struct sockaddr_in *)entry->ifa_addr;
        uint32_t host = ntohl(value->sin_addr.s_addr);
        if (host != 0 && (host >> 24) != 127) { *address = value->sin_addr.s_addr; found = 1; }
    }
    freeifaddrs(head);
    return observe("address", "eligible_assigned_ipv4", (int)count, 0, found);
}

static struct sockaddr_in endpoint(uint32_t address, uint16_t port) {
    struct sockaddr_in value = {0};
    value.sin_len = sizeof(value);
    value.sin_family = AF_INET;
    value.sin_addr.s_addr = address;
    value.sin_port = htons(port);
    return value;
}

static int new_socket(const char *scope, int reuse_addr, int reuse_port, int *owned) {
    if (!within_budget(scope)) return 0;
    errno = 0;
    *owned = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (!observe(scope, "socket", *owned, errno, *owned >= 0)) return 0;
    errno = 0;
    int result = fcntl(*owned, F_SETFD, FD_CLOEXEC), error = errno;
    if (!observe(scope, "cloexec", result, error, result == 0)) return 0;
    errno = 0;
    result = setsockopt(*owned, SOL_SOCKET, SO_REUSEADDR, &reuse_addr, sizeof(reuse_addr)); error = errno;
    if (!observe(scope, "set_reuseaddr", result, error, result == 0)) return 0;
    errno = 0;
    result = setsockopt(*owned, SOL_SOCKET, SO_REUSEPORT, &reuse_port, sizeof(reuse_port)); error = errno;
    return observe(scope, "set_reuseport", result, error, result == 0);
}

static int bind_listener(const char *scope, int fd, uint32_t address, uint16_t port) {
    struct sockaddr_in value = endpoint(address, port);
    errno = 0;
    int result = bind(fd, (struct sockaddr *)&value, sizeof(value)), error = errno;
    if (!observe(scope, "bind", result, error, result == 0)) return 0;
    errno = 0;
    result = listen(fd, 1); error = errno;
    return observe(scope, "listen", result, error, result == 0);
}

static int inspect(const char *scope, int fd, uint32_t address, uint16_t port,
                   int reuse_addr, struct socket_fdinfo *saved, int compare) {
    if (!within_budget(scope)) return 0;
    const int options[2] = {SO_REUSEADDR, SO_REUSEPORT};
    const int expected[2] = {reuse_addr, 0};
    const char *names[2] = {"get_reuseaddr", "get_reuseport"};
    for (int i = 0; i < 2; i++) {
        int value = -1; socklen_t size = sizeof(value);
        errno = 0;
        int result = getsockopt(fd, SOL_SOCKET, options[i], &value, &size), error = errno;
        /* Boolean socket options use zero for disabled and nonzero for enabled.
         * The exact kernel option mask is independently checked below. */
        if (!observe_details(scope, names[i], result, error,
                             result == 0 && size == sizeof(value) &&
                             (value != 0) == (expected[i] != 0), 1, value, size)) return 0;
    }
    struct sockaddr_in name = {0}; socklen_t size = sizeof(name);
    errno = 0;
    int result = getsockname(fd, (struct sockaddr *)&name, &size), error = errno;
    if (!observe(scope, "getsockname", result, error, result == 0 && size == sizeof(name)
                 && name.sin_family == AF_INET && name.sin_addr.s_addr == address
                 && ntohs(name.sin_port) == port)) return 0;
    struct socket_fdinfo info = {0};
    errno = 0;
    result = proc_pidfdinfo(getpid(), fd, PROC_PIDFDSOCKETINFO, &info, (int)sizeof(info)); error = errno;
    if (!observe(scope, "proc_pidfdinfo", result, error, result == (int)sizeof(info))) return 0;
    const struct socket_info *s = &info.psi;
    const struct tcp_sockinfo *tcp = &s->soi_proto.pri_tcp;
    const struct in_sockinfo *ip = &tcp->tcpsi_ini;
    int expected_options = reuse_addr ? SO_REUSEADDR : 0;
    int valid = s->soi_family == AF_INET && s->soi_type == SOCK_STREAM &&
        s->soi_protocol == IPPROTO_TCP && s->soi_kind == SOCKINFO_TCP &&
        s->soi_so != 0 && s->soi_pcb != 0 && ip->insi_gencnt != 0 &&
        tcp->tcpsi_state == TSI_S_LISTEN && ntohs((uint16_t)ip->insi_lport) == port &&
        ip->insi_laddr.ina_46.i46a_addr4.s_addr == address &&
        (s->soi_options & (SO_REUSEADDR | SO_REUSEPORT)) == expected_options;
    if (compare) valid = valid && s->soi_so == saved->psi.soi_so && s->soi_pcb == saved->psi.soi_pcb &&
        ip->insi_gencnt == saved->psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt;
    if (!observe(scope, compare ? "same_listening_identity" : "listening_identity", 0, 0, valid)) return 0;
    if (!compare) *saved = info;
    return within_budget(scope);
}

/* Do not retry close(EINTR): ownership becomes uncertain until actual process exit. */
static int close_owned(const char *scope, int *owned) {
    if (*owned < 0) return 1;
    int fd = *owned; *owned = -1;
    errno = 0;
    int result = close(fd), error = errno;
    if (result != 0) cleanup_unknown = 1;
    return observe(scope, "close", result, error, result == 0);
}

static int competitor(const char *scope, uint32_t address, uint16_t port,
                      int reuse, int occupied) {
    int fd = -1, ok = 0;
    if (!new_socket(scope, reuse, reuse, &fd)) goto done;
    struct sockaddr_in value = endpoint(address, port);
    errno = 0;
    int result = bind(fd, (struct sockaddr *)&value, sizeof(value)), error = errno;
    ok = observe(scope, "bind", result, error,
                 occupied ? result == -1 && error == EADDRINUSE : result == 0);
 done:
    if (!close_owned(scope, &fd)) ok = 0;
    return ok && within_budget(scope);
}

int main(int argc, char **argv) {
    (void)argv;
    int held[3] = {-1, -1, -1}, ok = 0;
    const char *roles[3] = {"wildcard", "loopback", "assigned_ipv4"};
    uint32_t addresses[3] = {htonl(INADDR_ANY), htonl(INADDR_LOOPBACK), 0};
    uint16_t port = 0;
    struct socket_fdinfo identities[3] = {0};
    struct timespec now = {0};
    errno = 0;
    int result = clock_gettime(CLOCK_MONOTONIC, &now), error = errno;
    if (!observe("start", "clock", result, error, result == 0 && now.tv_sec >= 0)) goto cleanup;
    started_ms = (uint64_t)now.tv_sec * 1000U + (uint64_t)now.tv_nsec / 1000000U;
    if (!observe("start", "no_arguments", argc, 0, argc == 1)) goto cleanup;
    if (!assigned_ipv4(&addresses[2])) goto cleanup;
    if (!new_socket("original", 0, 0, &held[0]) ||
        !bind_listener("original", held[0], addresses[0], 0)) goto cleanup;
    struct sockaddr_in original = {0}; socklen_t length = sizeof(original);
    errno = 0;
    result = getsockname(held[0], (struct sockaddr *)&original, &length); error = errno;
    if (!observe("original", "selected_port", result, error, result == 0 &&
                 length == sizeof(original) && original.sin_family == AF_INET &&
                 original.sin_addr.s_addr == addresses[0] && original.sin_port != 0)) goto cleanup;
    port = ntohs(original.sin_port);
    if (!inspect("original", held[0], addresses[0], port, 0, &identities[0], 0)) goto cleanup;
    for (int i = 1; i < 3; i++) {
        if (!new_socket(roles[i], 1, 0, &held[i]) ||
            !bind_listener(roles[i], held[i], addresses[i], port) ||
            !inspect(roles[i], held[i], addresses[i], port, 1, &identities[i], 0) ||
            !inspect("original_after_shadow", held[0], addresses[0], port, 0, &identities[0], 1)) goto cleanup;
    }
    for (int reuse = 0; reuse <= 1; reuse++) for (int i = 0; i < 3; i++) {
        char scope[80]; snprintf(scope, sizeof(scope), "occupied.reuse%d.%s", reuse, roles[i]);
        if (!competitor(scope, addresses[i], port, reuse, 1)) goto cleanup;
        occupied_passed++;
        for (int j = 0; j < 3; j++)
            if (!inspect(roles[j], held[j], addresses[j], port, j == 0 ? 0 : 1, &identities[j], 1)) goto cleanup;
    }
    /* Every reservation closes successfully before any released predicate. */
    for (int i = 2; i >= 0; i--) if (!close_owned(roles[i], &held[i])) goto cleanup;
    for (int reuse = 0; reuse <= 1; reuse++) for (int i = 0; i < 3; i++) {
        char scope[80]; snprintf(scope, sizeof(scope), "released.reuse%d.%s", reuse, roles[i]);
        if (!competitor(scope, addresses[i], port, reuse, 0)) goto cleanup;
        released_passed++;
    }
    ok = within_budget("complete") && occupied_passed == 6 && released_passed == 6;
 cleanup:
    for (int i = 2; i >= 0; i--) if (!close_owned(roles[i], &held[i])) ok = 0;
    int passed = ok && first_failure[0] == '\0' && !cleanup_unknown && !report_failed;
    if (printf("{\"event\":\"result\",\"passed\":%s,\"port\":%u,"
               "\"assignedIpv4HostOrder\":%" PRIu32 ",\"occupiedPassed\":%u,"
               "\"releasedPassed\":%u,\"firstFailure\":\"%s\",\"errno\":%d,"
               "\"operationResult\":%d,\"cleanupUnknown\":%s,\"scope\":\"single_process_only\"}\n",
               passed ? "true" : "false", (unsigned)port, ntohl(addresses[2]),
               occupied_passed, released_passed, first_failure, first_errno, first_result,
               cleanup_unknown ? "true" : "false") < 0 || fflush(stdout) != 0) return 70;
    return passed ? 0 : cleanup_unknown || report_failed ? 70 : 1;
}
