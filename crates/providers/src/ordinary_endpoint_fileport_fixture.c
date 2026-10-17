/* Standalone disposable fileport-custody fixture. Version3 transfers exactly
 * three original listener FDs in fixed roles from an audit-authenticated,
 * successfully spawned child. The parent converts each FD to a fileport and
 * closes every received FD before the child-death assertions. No Mach bootstrap/registered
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
#define CS_PROBE_VERSION 3
#define CS_PROBE_RESOURCES 3
#define CS_PROBE_LAST_MODE 7
#define CS_PROBE_WAIT_MS 3000
#define CS_PROBE_INTERFACE_LIMIT 1024
/* Descriptor order is part of this fixed protocol: wildcard, loopback, assigned.
 * assigned_ipv4 uses network byte order, port uses host byte order. */
struct probe_message { uint32_t kind, version, port, reserved, count, assigned_ipv4; };
_Static_assert(sizeof(struct probe_message) == 24, "fixed resource-set frame");
enum {
    CS_SET_MISSING = 141, CS_SET_EXTRA = 142, CS_SET_DUPLICATE = 143,
    CS_SET_ROLE = 144, CS_SET_ADDRESS = 145, CS_SET_FD_CLOSE = 146,
    CS_SET_COUNT = 147, CS_SET_PORT_CLOSE = 148, CS_SET_INSPECT = 149,
    CS_SET_NEGATIVE_MISSED = 150
};
enum {
    CS_CLEAN_RECEIVED = 1U, CS_CLEAN_FILEPORT = 2U, CS_CLEAN_CHILD = 4U,
    CS_CLEAN_CHANNEL = 8U, CS_CLEAN_LISTENER = 16U, CS_CLEAN_DIRECTORY_FD = 32U,
    CS_CLEAN_SOCKET_ENTRY = 64U, CS_CLEAN_DIRECTORY_ENTRY = 128U,
    CS_CLEAN_COMPETITOR = 256U, CS_CLEAN_MATERIALIZED = 512U,
    CS_CLEAN_CHILD_SOCKET = 1024U, CS_CLEAN_CHILD_CHANNEL = 2048U
};
static unsigned cleanup_bits;
static int first_cleanup, expected_refusal;
static void note_cleanup(unsigned bit, int stage) {
    cleanup_bits |= bit;
    if (first_cleanup == 0) first_cleanup = stage;
}
/* One fixed, failure-only record. Preserve the primary result even when cleanup
 * also fails; an expected refusal cannot pass if any cleanup is uncertain.
 * No process identity, path, errno text, socket handle or environment is printed. */
static int finish_result(int primary) {
    int result = primary != 0 ? primary : cleanup_bits != 0 ? first_cleanup : 0;
    if (result != 0) {
        char line[160];
        int size = snprintf(line, sizeof(line),
            "codeswitch_fileport_cleanup primary=%d expected=%d cleanup=%u first_cleanup=%d exit=%d\n",
            primary, expected_refusal, cleanup_bits, first_cleanup, result);
        /* This single-threaded disposable process exits immediately afterward.
         * A broken diagnostic pipe must not replace the original failure. */
        struct sigaction ignore = {0};
        ignore.sa_handler = SIG_IGN;
        if (sigemptyset(&ignore.sa_mask) == 0 && sigaction(SIGPIPE, &ignore, NULL) == 0 &&
            size > 0 && (size_t)size < sizeof(line))
            (void)write(STDERR_FILENO, line, (size_t)size);
    }
    return result;
}
static uint64_t probe_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0 || now.tv_sec < 0) return 0;
    return (uint64_t)now.tv_sec * 1000U + (uint64_t)now.tv_nsec / 1000000U;
}

/* Minimal native identity first: duplicate rejection must precede role checks. */
static int inspect_fileport(fileport_t port, struct socket_fdinfo *value) {
    memset(value, 0, sizeof(*value));
    if (proc_pidfileportinfo(getpid(), port, PROC_PIDFILEPORTSOCKETINFO,
                            value, sizeof(*value)) != sizeof(*value)) return 0;
    const struct socket_info *s = &value->psi;
    const struct tcp_sockinfo *tcp = &s->soi_proto.pri_tcp;
    const struct in_sockinfo *ip = &tcp->tcpsi_ini;
    return s->soi_family == AF_INET && s->soi_type == SOCK_STREAM &&
           s->soi_protocol == IPPROTO_TCP && s->soi_kind == SOCKINFO_TCP &&
           s->soi_so != 0 && s->soi_pcb != 0 && ip->insi_gencnt != 0 &&
           tcp->tcpsi_state == TSI_S_LISTEN;
}

static int same_socket(const struct socket_fdinfo *a,
                       const struct socket_fdinfo *b) {
    return a->psi.soi_so == b->psi.soi_so &&
           a->psi.soi_pcb == b->psi.soi_pcb &&
           a->psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt ==
               b->psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt;
}

static int inspect_set(const fileport_t held[CS_PROBE_RESOURCES], uint16_t port,
                       uint32_t assigned, struct socket_fdinfo values[CS_PROBE_RESOURCES]) {
    const uint32_t addresses[CS_PROBE_RESOURCES] = {
        htonl(INADDR_ANY), htonl(INADDR_LOOPBACK), assigned
    };
    for (int i = 0; i < CS_PROBE_RESOURCES; i++)
        if (!inspect_fileport(held[i], &values[i])) return CS_SET_INSPECT;
    for (int i = 0; i < CS_PROBE_RESOURCES; i++)
        for (int j = i + 1; j < CS_PROBE_RESOURCES; j++)
            if (same_socket(&values[i], &values[j])) return CS_SET_DUPLICATE;
    for (int i = 0; i < CS_PROBE_RESOURCES; i++) {
        const struct socket_info *s = &values[i].psi;
        const struct in_sockinfo *ip = &s->soi_proto.pri_tcp.tcpsi_ini;
        int flags = i == 0 ? 0 : SO_REUSEADDR;
        if (ntohs((uint16_t)ip->insi_lport) != port ||
            ip->insi_laddr.ina_46.i46a_addr4.s_addr != addresses[i] ||
            (s->soi_options & (SO_REUSEADDR | SO_REUSEPORT)) != flags) return CS_SET_ROLE;
    }
    return 0;
}

/* Consume local ownership once. A close error never authorizes a retry or pass. */
static int close_fd(int *owned) {
    if (*owned < 0) return 1;
    int fd = *owned; *owned = -1;
    return close(fd) == 0;
}
static int close_received(int owned[CS_PROBE_RESOURCES], unsigned cleanup_bit) {
    int ok = 1;
    for (int i = 0; i < CS_PROBE_RESOURCES; i++)
        if (!close_fd(&owned[i])) {
            note_cleanup(cleanup_bit, CS_SET_FD_CLOSE);
            ok = 0;
        }
    return ok;
}
static int release_set(fileport_t held[CS_PROBE_RESOURCES]) {
    int ok = 1;
    for (int i = CS_PROBE_RESOURCES - 1; i >= 0; i--) {
        fileport_t port = held[i]; held[i] = FILEPORT_NULL;
        if (port != FILEPORT_NULL && (!MACH_PORT_VALID(port) ||
            mach_port_deallocate(mach_task_self(), port) != KERN_SUCCESS)) {
            note_cleanup(CS_CLEAN_FILEPORT, CS_SET_PORT_CLOSE);
            ok = 0;
        }
    }
    return ok;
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
    if (!close_fd(&fd)) {
        note_cleanup(CS_CLEAN_COMPETITOR, CS_SET_FD_CLOSE);
    }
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
/* All IPC waits consume the same original three-second interval. Version3 has
 * one fixed24-byte frame and exactly3 rights. No retries, second peer, variable
 * count, larger-message fallback or late deadline. */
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
 * kernel bounds and constructs each cmsghdr; no untrusted inline offset is used.
 * Missing/extra counts are distinguished only after exact framing and EOF. */
static int receive_original(int fd, uint64_t started, struct probe_message *message,
                            int original[CS_PROBE_RESOURCES]) {
    unsigned char bytes[sizeof(*message) + 1];
    size_t used = 0;
    int received[CS_PROBE_RESOURCES] = {-1, -1, -1};
    int rights = 0, valid = 1, cleanup_ok = 1;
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
                if (got < 0) valid = 0;
                else if (rights <= CS_PROBE_RESOURCES) received[rights - 1] = got;
                else if (!close_fd(&got)) {
                    note_cleanup(CS_CLEAN_RECEIVED, CS_SET_FD_CLOSE);
                    cleanup_ok = 0;
                }
            }
        }
        if (header.msg_flags & (MSG_TRUNC | MSG_CTRUNC)) valid = 0;
        if (!valid) break;
        if (size == 0) break;
        used += (size_t)size;
        if (used > sizeof(*message)) { valid = 0; break; }
    }
    int result = !valid || used != sizeof(*message) ? 140 :
        rights < CS_PROBE_RESOURCES ? CS_SET_MISSING :
        rights > CS_PROBE_RESOURCES ? CS_SET_EXTRA : 0;
    if (valid && used == sizeof(*message)) memcpy(message, bytes, sizeof(*message));
    if (result == 0) {
        for (int i = 0; i < CS_PROBE_RESOURCES; i++)
            if (received[i] < 0 || fcntl(received[i], F_SETFD, FD_CLOEXEC) != 0) result = 140;
    }
    if (result != 0 || !cleanup_ok) {
        if (!close_received(received, CS_CLEAN_RECEIVED)) cleanup_ok = 0;
        /* Keep the primary shape/count rejection; cleanup evidence is separate. */
        return result != 0 ? result : cleanup_ok ? 0 : CS_SET_FD_CLOSE;
    }
    for (int i = 0; i < CS_PROBE_RESOURCES; i++) original[i] = received[i];
    return 0;
}
static int fileport_child(const char *path, int mode) {
    if (!single_threaded()) return 1;
    int sockets[CS_PROBE_RESOURCES] = {-1, -1, -1}, channel = -1;
    uint32_t assigned = 0;
    if (!assigned_ipv4(&assigned)) return 2;
    uint32_t addresses[CS_PROBE_RESOURCES] = {
        htonl(INADDR_ANY), htonl(INADDR_LOOPBACK), assigned
    };
    int zero = 0, one = 1, result = 3;
    uint16_t port = 0;
    for (int i = 0; i < CS_PROBE_RESOURCES; i++) {
        sockets[i] = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (sockets[i] < 0) { result = 2; goto done; }
        int reuse = i == 0 ? 0 : 1;
        if (setsockopt(sockets[i], SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse)) != 0 ||
            setsockopt(sockets[i], SOL_SOCKET, SO_REUSEPORT, &zero, sizeof(zero)) != 0 ||
            fcntl(sockets[i], F_SETFD, FD_CLOEXEC) != 0) goto done;
        struct sockaddr_in endpoint = {0};
        endpoint.sin_len = sizeof(endpoint); endpoint.sin_family = AF_INET;
        endpoint.sin_addr.s_addr = addresses[i]; endpoint.sin_port = htons(port);
        socklen_t length = sizeof(endpoint);
        if (bind(sockets[i], (struct sockaddr *)&endpoint, sizeof(endpoint)) != 0 ||
            listen(sockets[i], 1) != 0 ||
            getsockname(sockets[i], (struct sockaddr *)&endpoint, &length) != 0 ||
            length != sizeof(endpoint) || endpoint.sin_family != AF_INET ||
            endpoint.sin_addr.s_addr != addresses[i] || endpoint.sin_port == 0 ||
            (i != 0 && ntohs(endpoint.sin_port) != port)) { result = 4; goto done; }
        if (i == 0) port = ntohs(endpoint.sin_port);
    }
    struct sockaddr_un address;
    if (!local_address(path, &address)) { result = 5; goto done; }
    channel = socket(AF_UNIX, SOCK_STREAM, 0);
    if (channel < 0 || !cloexec_nonblocking(channel) ||
        setsockopt(channel, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one)) != 0) { result = 5; goto done; }
    uint64_t started = probe_ms();
    if (connect(channel, (struct sockaddr *)&address, sizeof(address)) != 0 && errno != EINPROGRESS) { result = 5; goto done; }
    if (!ready(channel, POLLOUT, started)) { result = 5; goto done; }
    int connection_error = 0; socklen_t length = sizeof(connection_error);
    if (getsockopt(channel, SOL_SOCKET, SO_ERROR, &connection_error, &length) != 0 || connection_error) { result = 5; goto done; }
    struct probe_message message = {CS_PROBE_MESSAGE, mode == 2 ? CS_PROBE_VERSION + 1 : CS_PROBE_VERSION,
        port, 0, CS_PROBE_RESOURCES, mode == 7 ? assigned ^ htonl(1) : assigned};
    int sent[CS_PROBE_RESOURCES + 1] = {sockets[0], sockets[1], sockets[2], sockets[0]};
    int count = mode == 3 ? CS_PROBE_RESOURCES - 1 : mode == 4 ? CS_PROBE_RESOURCES + 1 : CS_PROBE_RESOURCES;
    if (mode == 5) sent[1] = sockets[0];
    if (mode == 6) { sent[0] = sockets[1]; sent[1] = sockets[0]; }
    struct iovec vector = {&message, sizeof(message)};
    union { struct cmsghdr align; unsigned char bytes[CMSG_SPACE(sizeof(sent))]; } control = {0};
    struct msghdr header = {0}; header.msg_iov = &vector; header.msg_iovlen = 1;
    header.msg_control = control.bytes; header.msg_controllen = CMSG_SPACE(sizeof(int) * (size_t)count);
    struct cmsghdr *right = CMSG_FIRSTHDR(&header);
    right->cmsg_level = SOL_SOCKET; right->cmsg_type = SCM_RIGHTS; right->cmsg_len = CMSG_LEN(sizeof(int) * (size_t)count);
    memcpy(CMSG_DATA(right), sent, sizeof(int) * (size_t)count);
    /* One attempt: a short/failed send never sends any descriptor again. */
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
    if (!close_fd(&channel)) note_cleanup(CS_CLEAN_CHILD_CHANNEL, CS_SET_FD_CLOSE);
    (void)close_received(sockets, CS_CLEAN_CHILD_SOCKET);
    return result != 0 ? result : cleanup_bits != 0 ? first_cleanup : 0;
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
    if (mode < 0 || mode > CS_PROBE_LAST_MODE || !single_threaded()) return 10;
    uint32_t other = 0;
    if (!assigned_ipv4(&other)) return 11;
    char directory[] = "/private/tmp/codeswitch-fileport-XXXXXX";
    if (!mkdtemp(directory)) return 116;
    int directory_fd = open(directory, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    struct stat original_directory = {0};
    int listener = -1, channel = -1, bound = 0, result = 117;
    int transferred[CS_PROBE_RESOURCES] = {-1, -1, -1};
    fileport_t held[CS_PROBE_RESOURCES] = {FILEPORT_NULL, FILEPORT_NULL, FILEPORT_NULL};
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
    int received = receive_original(channel, started, &message, transferred);
    if (received != 0 && received != CS_SET_MISSING && received != CS_SET_EXTRA) { result = received; goto done; }
    if (message.kind != CS_PROBE_MESSAGE || message.reserved != 0) { result = 35; goto done; }
    if (!message.port || message.port > 65535) { result = 40; goto done; }
    if (message.count != CS_PROBE_RESOURCES) { result = CS_SET_COUNT; goto done; }
    if (mode == 2) {
        result = received == 0 && message.version == CS_PROBE_VERSION + 1 &&
            message.assigned_ipv4 == other ? 0 : 18;
        if (result == 0) expected_refusal = 17;
        goto done;
    }
    if (message.version != CS_PROBE_VERSION) goto done;
    if (message.assigned_ipv4 != other) {
        result = mode == 7 && received == 0 &&
            message.assigned_ipv4 == (other ^ htonl(1)) ? 0 : CS_SET_ADDRESS;
        if (result == 0) expected_refusal = CS_SET_ADDRESS;
        goto done;
    }
    if (mode == 7) { result = CS_SET_NEGATIVE_MISSED; goto done; }
    if (received != 0) {
        result = (mode == 3 && received == CS_SET_MISSING) ||
                 (mode == 4 && received == CS_SET_EXTRA) ? 0 : received;
        if (result == 0) expected_refusal = received;
        goto done;
    }
    if (mode == 3 || mode == 4) { result = CS_SET_NEGATIVE_MISSED; goto done; }
    /* FD transfer is only transport. Every received FD closes before death;
     * all subsequent custody assertions use the exact three fileports only. */
    for (int i = 0; i < CS_PROBE_RESOURCES; i++)
        if (fileport_makeport(transferred[i], &held[i]) != 0 || !MACH_PORT_VALID(held[i])) { result = 19; goto done; }
    if (!close_received(transferred, CS_CLEAN_RECEIVED)) { result = CS_SET_FD_CLOSE; goto done; }
    uint16_t port = (uint16_t)message.port;
    struct socket_fdinfo before[CS_PROBE_RESOURCES], after[CS_PROBE_RESOURCES];
    int inspected = inspect_set(held, port, other, before);
    if (inspected != 0) {
        result = (mode == 5 && inspected == CS_SET_DUPLICATE) ||
                 (mode == 6 && inspected == CS_SET_ROLE) ? 0 : inspected;
        if (result == 0) expected_refusal = inspected;
        goto done;
    }
    if (mode == 5 || mode == 6) { result = CS_SET_NEGATIVE_MISSED; goto done; }
    if (!stop_and_reap(&child)) {
        note_cleanup(CS_CLEAN_CHILD, 26);
        result = 20; goto done;
    }
    if (inspect_set(held, port, other, after) != 0) { result = 21; goto done; }
    for (int i = 0; i < CS_PROBE_RESOURCES; i++)
        if (!same_socket(&before[i], &after[i])) { result = 21; goto done; }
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
        int fd = fileport_makefd(held[0]);
        if (fd < 0) { result = 23; goto done; }
        struct sockaddr_in endpoint;
        socklen_t size = sizeof(endpoint);
        int ok = getsockname(fd, (struct sockaddr *)&endpoint, &size) == 0 &&
            size == sizeof(endpoint) && endpoint.sin_family == AF_INET &&
            endpoint.sin_addr.s_addr == htonl(INADDR_ANY) && ntohs(endpoint.sin_port) == port;
        int closed = close_fd(&fd);
        if (!closed) note_cleanup(CS_CLEAN_MATERIALIZED, CS_SET_FD_CLOSE);
        if (!ok) { result = 24; goto done; }
        if (!closed) { result = CS_SET_FD_CLOSE; goto done; }
    }
    if (!release_set(held)) { result = CS_SET_PORT_CLOSE; goto done; }
    result = 0;
    for (int reuse = 0; reuse <= 1; reuse++)
        if (!competitor(htonl(INADDR_ANY), port, reuse, 0) ||
            !competitor(htonl(INADDR_LOOPBACK), port, reuse, 0) ||
            !competitor(other, port, reuse, 0)) result = 25;
done:
    (void)close_received(transferred, CS_CLEAN_RECEIVED);
    if (child > 0 && !stop_and_reap(&child)) note_cleanup(CS_CLEAN_CHILD, 26);
    (void)release_set(held);
    if (!close_fd(&channel)) note_cleanup(CS_CLEAN_CHANNEL, CS_SET_FD_CLOSE);
    if (!close_fd(&listener)) note_cleanup(CS_CLEAN_LISTENER, CS_SET_FD_CLOSE);
    if (directory_fd >= 0) {
        struct stat entry, named;
        int same = lstat(directory, &named) == 0 && S_ISDIR(named.st_mode) &&
            named.st_dev == original_directory.st_dev && named.st_ino == original_directory.st_ino;
        if (bound && (!same || fstatat(directory_fd, "endpoint", &entry, AT_SYMLINK_NOFOLLOW) != 0 ||
                !S_ISSOCK(entry.st_mode) || entry.st_uid != geteuid() ||
                unlinkat(directory_fd, "endpoint", 0) != 0)) note_cleanup(CS_CLEAN_SOCKET_ENTRY, 118);
        if (!same || rmdir(directory) != 0) note_cleanup(CS_CLEAN_DIRECTORY_ENTRY, 119);
        if (!close_fd(&directory_fd)) note_cleanup(CS_CLEAN_DIRECTORY_FD, CS_SET_FD_CLOSE);
    } else {
        /* Without the owned directory observation, do not delete by pathname. */
        note_cleanup(CS_CLEAN_DIRECTORY_ENTRY, 119);
    }
    return result;
}
int main(int argc, char **argv) {
    if (argc < 2 || argv[0][0] != '/') return 52;
    if (argc == 4 && strcmp(argv[1], "--fileport-child") == 0) {
        const char prefix[] = "/private/tmp/codeswitch-fileport-";
        size_t prefix_length = sizeof(prefix) - 1;
        if (argv[2][0] < '0' || argv[2][0] > '0' + CS_PROBE_LAST_MODE || argv[2][1] != '\0' ||
            strnlen(argv[3], sizeof(((struct sockaddr_un *)0)->sun_path)) != prefix_length + 6 + sizeof("/endpoint") - 1 ||
            strncmp(argv[3], prefix, prefix_length) != 0 ||
            strcmp(argv[3] + prefix_length + 6, "/endpoint") != 0) return 53;
        for (size_t i = prefix_length; i < prefix_length + 6; i++)
            if (!((argv[3][i] >= 'a' && argv[3][i] <= 'z') ||
                  (argv[3][i] >= 'A' && argv[3][i] <= 'Z') ||
                  (argv[3][i] >= '0' && argv[3][i] <= '9'))) return 53;
        return fileport_child(argv[3], argv[2][0] - '0');
    }
    if (argc != 2 || argv[1][0] < '0' || argv[1][0] > '0' + CS_PROBE_LAST_MODE || argv[1][1] != '\0') return 52;
    return finish_result(fileport_parent(argv[0], argv[1][0] - '0'));
}
