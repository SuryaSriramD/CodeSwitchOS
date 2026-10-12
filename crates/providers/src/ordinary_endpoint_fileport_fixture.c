/* Standalone disposable fileport-custody fixture. A private Unix socket
 * transfers exactly one original listener FD from an audit-authenticated
 * successfully spawned child. The parent converts that FD to a fileport and
 * closes the FD before the child-death assertions. No Mach bootstrap/registered
 * port table or system service is changed. This does NOT qualify the official
 * provider's transport, fileport inheritance, descendants or containment. */
#include <arpa/inet.h>
#include <bsm/libbsm.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <libproc.h>
#include <mach/mach.h>
#include <poll.h>
#include <spawn.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/fileport.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#define CS_PROBE_MESSAGE 0x43534550
#define CS_PROBE_VERSION 2
#define CS_PROBE_WAIT_MS 3000
#define CS_PROBE_INTERFACE_LIMIT 1024
struct probe_message { uint32_t kind, version, port, reserved; };
static uint64_t probe_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0 || now.tv_sec < 0) return 0;
    return (uint64_t)now.tv_sec * 1000U + (uint64_t)now.tv_nsec / 1000000U;
}

static int inspect_fileport(fileport_t port, uint16_t expected,
                            struct socket_fdinfo *value) {
    memset(value, 0, sizeof(*value));
    if (proc_pidfileportinfo(getpid(), port, PROC_PIDFILEPORTSOCKETINFO,
                            value, sizeof(*value)) != sizeof(*value)) return 0;
    const struct socket_info *s = &value->psi;
    const struct tcp_sockinfo *tcp = &s->soi_proto.pri_tcp;
    const struct in_sockinfo *ip = &tcp->tcpsi_ini;
    return s->soi_family == AF_INET && s->soi_type == SOCK_STREAM &&
           s->soi_protocol == IPPROTO_TCP && s->soi_kind == SOCKINFO_TCP &&
           s->soi_so != 0 && s->soi_pcb != 0 && ip->insi_gencnt != 0 &&
           tcp->tcpsi_state == TSI_S_LISTEN &&
           ntohs((uint16_t)ip->insi_lport) == expected &&
           ip->insi_laddr.ina_46.i46a_addr4.s_addr == htonl(INADDR_ANY) &&
           (s->soi_options & (SO_REUSEADDR | SO_REUSEPORT)) == 0;
}

static int same_socket(const struct socket_fdinfo *a,
                       const struct socket_fdinfo *b) {
    return a->psi.soi_so == b->psi.soi_so &&
           a->psi.soi_pcb == b->psi.soi_pcb &&
           a->psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt ==
               b->psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt;
}

/* Fixed diagnostics only: 0=unexpected bind success, 1=EPERM, 2=other. */
static int competitor_detail = 2;
static int competitor(uint32_t address, uint16_t port, int reuse, int occupied) {
    competitor_detail = 2;
    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd < 0) return 0;
    int ok = 1;
    if (setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse)) != 0 ||
        setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &reuse, sizeof(reuse)) != 0)
        ok = 0;
    struct sockaddr_in endpoint = {0};
    endpoint.sin_len = sizeof(endpoint);
    endpoint.sin_family = AF_INET;
    endpoint.sin_port = htons(port);
    endpoint.sin_addr.s_addr = address;
    errno = 0;
    int result = ok ? bind(fd, (struct sockaddr *)&endpoint, sizeof(endpoint)) : -1;
    int error = errno;
    competitor_detail = result == 0 ? 0 : error == EPERM ? 1 : 2;
    close(fd);
    return ok && (occupied ? result == -1 && error == EADDRINUSE : result == 0);
}

static int assigned_ipv4(uint32_t *address) {
    struct ifaddrs *head = NULL;
    if (getifaddrs(&head) != 0) return 0;
    int found = 0;
    unsigned count = 0;
    for (struct ifaddrs *entry = head; entry != NULL; entry = entry->ifa_next) {
        if (++count > CS_PROBE_INTERFACE_LIMIT) { found = 0; break; }
        if (entry->ifa_addr == NULL || entry->ifa_addr->sa_family != AF_INET) continue;
        const struct sockaddr_in *value = (const struct sockaddr_in *)entry->ifa_addr;
        uint32_t host = ntohl(value->sin_addr.s_addr);
        if (host != 0 && (host >> 24) != 127) { *address = value->sin_addr.s_addr; found = 1; }
    }
    freeifaddrs(head);
    return found;
}

static int stop_and_reap(pid_t *owned) {
    pid_t pid = *owned;
    if (pid <= 0) return 0;
    /* The successful spawn created this exact unreaped child. It has not
     * been reaped anywhere else, so this never adopts a caller-selected PID. */
    if (kill(pid, SIGKILL) != 0 && errno != ESRCH) return 0;
    uint64_t started = probe_ms();
    while (started != 0 && probe_ms() - started < CS_PROBE_WAIT_MS) {
        int status = 0;
        pid_t result = waitpid(pid, &status, WNOHANG);
        if (result == pid) {
            *owned = -1; /* Reaped: never signal this numeric PID again. */
            return WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL;
        }
        if (result < 0 && errno != EINTR) {
            if (errno == ECHILD) *owned = -1;
            return 0;
        }
        struct timespec delay = {0, 1000000};
        nanosleep(&delay, NULL);
    }
    return 0;
}

static int single_threaded(void) {
    struct proc_taskinfo info = {0};
    return proc_pidinfo(getpid(), PROC_PIDTASKINFO, 0, &info, sizeof(info)) == sizeof(info) &&
           info.pti_threadnum == 1;
}
/* All IPC waits consume the same original three-second interval. No response
 * retries, second peer, larger message, extra descriptor or late deadline. */
static int ready(int fd, short events, uint64_t started) {
    for (;;) {
        uint64_t now = probe_ms();
        if (!started || !now || now < started || now - started >= CS_PROBE_WAIT_MS) return 0;
        struct pollfd selected = {fd, events, 0};
        int result = poll(&selected, 1, (int)(CS_PROBE_WAIT_MS - (now - started)));
        if (result < 0 && errno == EINTR) continue;
        return result == 1 && (selected.revents & (events | POLLHUP)) &&
            !(selected.revents & (POLLERR | POLLNVAL));
    }
}
static int cloexec_nonblocking(int fd) {
    int flags = fcntl(fd, F_GETFL);
    return flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0 &&
        fcntl(fd, F_SETFD, FD_CLOEXEC) == 0;
}
static int local_address(const char *path, struct sockaddr_un *address) {
    size_t size = strnlen(path, sizeof(address->sun_path));
    if (!size || size >= sizeof(address->sun_path) || path[0] != '/') return 0;
    memset(address, 0, sizeof(*address));
    address->sun_family = AF_UNIX;
    address->sun_len = sizeof(*address);
    memcpy(address->sun_path, path, size + 1);
    return 1;
}
/* Same successfully spawned child, not a PID supplied by the caller. The
 * original remains unreaped throughout this kernel audit-peer observation. */
static int exact_peer(int fd, pid_t child) {
    audit_token_t token = {0};
    socklen_t length = sizeof(token);
    if (getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &length) != 0)
        return errno == EINVAL ? 106 : errno == ENOPROTOOPT ? 107 : errno == EPERM ? 108 : errno == ENOTCONN ? 113 : errno == EOPNOTSUPP ? 114 : errno == EACCES ? 115 : 109;
    if (length != sizeof(token)) return 110;
    if (audit_token_to_pid(token) != child) return 111;
    if (audit_token_to_euid(token) != geteuid()) return 112;
    return 0;
}
/* Close every installed FD even for a malformed/extra/truncated transfer. The
 * kernel bounds and constructs each cmsghdr; no untrusted inline offset is used. */
static int receive_original(int fd, uint64_t started, struct probe_message *message, int *original) {
    unsigned char bytes[sizeof(*message) + 1];
    size_t used = 0;
    int received = -1, rights = 0, valid = 1;
    for (;;) {
        if (!ready(fd, POLLIN, started)) { valid = 0; break; }
        union { struct cmsghdr align; unsigned char bytes[CMSG_SPACE(sizeof(int) * 8)]; } control = {0};
        struct iovec vector = {bytes + used, sizeof(bytes) - used};
        struct msghdr header = {0};
        header.msg_iov = &vector; header.msg_iovlen = 1;
        header.msg_control = control.bytes; header.msg_controllen = sizeof(control.bytes);
        ssize_t size = recvmsg(fd, &header, MSG_DONTWAIT);
        if (size < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (size < 0) { valid = 0; break; }
        for (struct cmsghdr *item = CMSG_FIRSTHDR(&header); item; item = CMSG_NXTHDR(&header, item)) {
            if (item->cmsg_level != SOL_SOCKET || item->cmsg_type != SCM_RIGHTS ||
                item->cmsg_len < CMSG_LEN(0)) { valid = 0; continue; }
            size_t payload = item->cmsg_len - CMSG_LEN(0);
            if (payload % sizeof(int) != 0) valid = 0;
            size_t count = payload / sizeof(int);
            for (size_t i = 0; i < count; i++) {
                int got; memcpy(&got, CMSG_DATA(item) + i * sizeof(int), sizeof(got));
                rights++;
                if (received < 0 && got >= 0) received = got;
                else { if (got >= 0) close(got); valid = 0; }
            }
        }
        if (header.msg_flags & (MSG_TRUNC | MSG_CTRUNC)) valid = 0;
        if (!valid) break;
        if (size == 0) break;
        used += (size_t)size;
        if (used > sizeof(*message)) { valid = 0; break; }
    }
    if (!valid || used != sizeof(*message) || rights != 1 || received < 0 ||
        fcntl(received, F_SETFD, FD_CLOEXEC) != 0) {
        if (received >= 0) close(received);
        return 0;
    }
    memcpy(message, bytes, sizeof(*message));
    *original = received;
    return 1;
}
static int fileport_child(const char *path, int malformed) {
    if (!single_threaded()) return 1;
    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP), channel = -1;
    if (fd < 0) return 2;
    int zero = 0, one = 1, result = 3;
    if (setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &zero, sizeof(zero)) != 0 ||
        setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &zero, sizeof(zero)) != 0 ||
        fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) goto done;
    struct sockaddr_in endpoint = {0};
    endpoint.sin_len = sizeof(endpoint); endpoint.sin_family = AF_INET;
    endpoint.sin_addr.s_addr = htonl(INADDR_ANY);
    socklen_t length = sizeof(endpoint);
    if (bind(fd, (struct sockaddr *)&endpoint, sizeof(endpoint)) != 0 || listen(fd, 1) != 0 ||
        getsockname(fd, (struct sockaddr *)&endpoint, &length) != 0 ||
        length != sizeof(endpoint) || endpoint.sin_port == 0) { result = 4; goto done; }
    struct sockaddr_un address;
    if (!local_address(path, &address)) { result = 5; goto done; }
    channel = socket(AF_UNIX, SOCK_STREAM, 0);
    if (channel < 0 || !cloexec_nonblocking(channel) ||
        setsockopt(channel, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one)) != 0) { result = 5; goto done; }
    uint64_t started = probe_ms();
    if (connect(channel, (struct sockaddr *)&address, sizeof(address)) != 0 && errno != EINPROGRESS) { result = 5; goto done; }
    if (!ready(channel, POLLOUT, started)) { result = 5; goto done; }
    int connection_error = 0; length = sizeof(connection_error);
    if (getsockopt(channel, SOL_SOCKET, SO_ERROR, &connection_error, &length) != 0 || connection_error) { result = 5; goto done; }
    struct probe_message message = {CS_PROBE_MESSAGE, malformed ? CS_PROBE_VERSION + 1 : CS_PROBE_VERSION, ntohs(endpoint.sin_port), 0};
    struct iovec vector = {&message, sizeof(message)};
    union { struct cmsghdr align; unsigned char bytes[CMSG_SPACE(sizeof(int))]; } control = {0};
    struct msghdr header = {0}; header.msg_iov = &vector; header.msg_iovlen = 1;
    header.msg_control = control.bytes; header.msg_controllen = sizeof(control.bytes);
    struct cmsghdr *right = CMSG_FIRSTHDR(&header);
    right->cmsg_level = SOL_SOCKET; right->cmsg_type = SCM_RIGHTS; right->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(right), &fd, sizeof(fd));
    /* One attempt: a short/failed send never sends the descriptor again. */
    if (sendmsg(channel, &header, 0) != sizeof(message)) { result = 6; goto done; }
    /* Keep the authenticated peer connected until reaped. SHUT_WR provides the
     * exact frame EOF without destroying its kernel peer credentials. */
    if (shutdown(channel, SHUT_WR) != 0) { result = 7; goto done; }
    started = probe_ms();
    while (started && probe_ms() - started < CS_PROBE_WAIT_MS) {
        struct timespec delay = {0, 1000000}; nanosleep(&delay, NULL);
    }
    result = 0;
done:
    if (channel >= 0) close(channel);
    close(fd);
    return result;
}
static int spawn_child(const char *executable, const char *path, int mode, pid_t *child) {
    posix_spawnattr_t attributes; posix_spawn_file_actions_t actions;
    if (posix_spawnattr_init(&attributes) != 0) return 58;
    if (posix_spawn_file_actions_init(&actions) != 0) { posix_spawnattr_destroy(&attributes); return 58; }
    int error = posix_spawnattr_setflags(&attributes, POSIX_SPAWN_CLOEXEC_DEFAULT);
    for (int fd = 0; fd < 3 && !error; fd++)
        error = posix_spawn_file_actions_addopen(&actions, fd, "/dev/null", O_RDWR, 0);
    char selected[] = {(char)('0' + mode), '\0'};
    char *argv[] = {(char *)executable, "--fileport-child", selected, (char *)path, NULL};
    char *environment[] = {NULL};
    if (!error) error = posix_spawn(child, executable, &actions, &attributes, argv, environment);
    posix_spawn_file_actions_destroy(&actions); posix_spawnattr_destroy(&attributes);
    return error ? 59 : 0;
}
static int fileport_parent(const char *executable, int mode) {
    if (mode < 0 || mode > 2 || !single_threaded()) return 10;
    uint32_t other = 0;
    if (!assigned_ipv4(&other)) return 11;
    char directory[] = "/private/tmp/codeswitch-fileport-XXXXXX";
    if (!mkdtemp(directory)) return 116;
    int directory_fd = open(directory, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    struct stat original_directory = {0};
    int listener = -1, channel = -1, transferred = -1, bound = 0, result = 117;
    fileport_t held = FILEPORT_NULL;
    pid_t child = -1;
    if (directory_fd < 0 || fstat(directory_fd, &original_directory) != 0 ||
        !S_ISDIR(original_directory.st_mode) || original_directory.st_uid != geteuid() ||
        (original_directory.st_mode & 077) != 0) goto done;
    char path[sizeof(((struct sockaddr_un *)0)->sun_path)];
    if (snprintf(path, sizeof(path), "%s/endpoint", directory) >= (int)sizeof(path)) goto done;
    struct sockaddr_un address;
    if (!local_address(path, &address)) goto done;
    listener = socket(AF_UNIX, SOCK_STREAM, 0);
    if (listener < 0 || !cloexec_nonblocking(listener)) goto done;
    if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0) goto done;
    bound = 1;
    if (listen(listener, 1) != 0) goto done;
    result = spawn_child(executable, path, mode, &child);
    if (result) goto done;
    uint64_t started = probe_ms();
    result = 17;
    if (!ready(listener, POLLIN, started)) { result = 138; goto done; }
    channel = accept(listener, NULL, NULL);
    if (channel < 0 || !cloexec_nonblocking(channel)) { result = 139; goto done; }
    result = exact_peer(channel, child);
    if (result) goto done;
    result = 17;
    struct probe_message message = {0};
    if (!receive_original(channel, started, &message, &transferred)) { result = 140; goto done; }
    if (message.kind != CS_PROBE_MESSAGE || message.reserved != 0) { result = 35; goto done; }
    if (!message.port || message.port > 65535) { result = 40; goto done; }
    if (mode == 2) {
        result = message.version != CS_PROBE_VERSION ? 0 : 18;
        goto done;
    }
    if (message.version != CS_PROBE_VERSION) goto done;
    /* FD transfer is only transport. All custody assertions below use this
     * exact fileport after the received FD is closed. */
    if (fileport_makeport(transferred, &held) != 0) { result = 19; goto done; }
    close(transferred); transferred = -1;
    uint16_t port = (uint16_t)message.port;
    struct socket_fdinfo before, after;
    if (!inspect_fileport(held, port, &before)) { result = 19; goto done; }
    if (!stop_and_reap(&child)) { result = 20; goto done; }
    if (!inspect_fileport(held, port, &after) || !same_socket(&before, &after)) { result = 21; goto done; }
    uint32_t candidates[3] = {htonl(INADDR_ANY), htonl(INADDR_LOOPBACK), other};
    for (int reuse = 0; reuse <= 1; reuse++) {
        for (int candidate = 0; candidate < 3; candidate++) {
            if (!competitor(candidates[candidate], port, reuse, 1)) {
                result = 120 + (reuse * 3 + candidate) * 3 + competitor_detail;
                goto done;
            }
        }
    }
    if (mode == 1) {
        /* Negative design evidence: this send right is a usable socket
         * capability, not an inert or non-droppable provider lifetime token. */
        int fd = fileport_makefd(held);
        if (fd < 0) { result = 23; goto done; }
        struct sockaddr_in endpoint;
        socklen_t size = sizeof(endpoint);
        int ok = getsockname(fd, (struct sockaddr *)&endpoint, &size) == 0 &&
            size == sizeof(endpoint) && endpoint.sin_family == AF_INET &&
            endpoint.sin_addr.s_addr == htonl(INADDR_ANY) && ntohs(endpoint.sin_port) == port;
        close(fd);
        if (!ok) { result = 24; goto done; }
    }
    if (mach_port_deallocate(mach_task_self(), held) != KERN_SUCCESS) { result = 27; goto done; }
    held = FILEPORT_NULL;
    result = 0;
    for (int reuse = 0; reuse <= 1; reuse++)
        if (!competitor(htonl(INADDR_ANY), port, reuse, 0) ||
            !competitor(htonl(INADDR_LOOPBACK), port, reuse, 0) ||
            !competitor(other, port, reuse, 0)) result = 25;
done:
    if (transferred >= 0) close(transferred);
    if (child > 0 && !stop_and_reap(&child) && result == 0) result = 26;
    if (MACH_PORT_VALID(held) && mach_port_deallocate(mach_task_self(), held) != KERN_SUCCESS && result == 0) result = 27;
    if (channel >= 0) close(channel);
    if (listener >= 0) close(listener);
    if (directory_fd >= 0) {
        struct stat entry, named;
        int same = lstat(directory, &named) == 0 && S_ISDIR(named.st_mode) &&
            named.st_dev == original_directory.st_dev && named.st_ino == original_directory.st_ino;
        if (bound && (!same || fstatat(directory_fd, "endpoint", &entry, AT_SYMLINK_NOFOLLOW) != 0 ||
                !S_ISSOCK(entry.st_mode) || entry.st_uid != geteuid() ||
                unlinkat(directory_fd, "endpoint", 0) != 0) && result == 0) result = 118;
        if (same && rmdir(directory) != 0 && result == 0) result = 119;
        close(directory_fd);
    }
    return result;
}
int main(int argc, char **argv) {
    if (argc < 2 || argv[0][0] != '/') return 52;
    if (argc == 4 && strcmp(argv[1], "--fileport-child") == 0) {
        const char prefix[] = "/private/tmp/codeswitch-fileport-";
        size_t prefix_length = sizeof(prefix) - 1;
        if (argv[2][0] < '0' || argv[2][0] > '2' || argv[2][1] != '\0' ||
            strnlen(argv[3], sizeof(((struct sockaddr_un *)0)->sun_path)) != prefix_length + 6 + sizeof("/endpoint") - 1 ||
            strncmp(argv[3], prefix, prefix_length) != 0 ||
            strcmp(argv[3] + prefix_length + 6, "/endpoint") != 0) return 53;
        for (size_t i = prefix_length; i < prefix_length + 6; i++)
            if (!((argv[3][i] >= 'a' && argv[3][i] <= 'z') ||
                  (argv[3][i] >= 'A' && argv[3][i] <= 'Z') ||
                  (argv[3][i] >= '0' && argv[3][i] <= '9'))) return 53;
        return fileport_child(argv[3], argv[2][0] == '2');
    }
    if (argc != 2 || argv[1][0] < '0' || argv[1][0] > '2' || argv[1][1] != '\0') return 52;
    return fileport_parent(argv[0], argv[1][0] - '0');
}
