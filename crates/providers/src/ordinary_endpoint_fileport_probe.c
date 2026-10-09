/* Disposable test entry points only; no production Rust caller or helper purpose.
 * The actual helper is this test executable, selected by one exact test name.
 * No provider, credential, external socket, DNS or host configuration is used.
 * Fileport/kernel/PID names never leave these private fixed SDK functions. */
#include <arpa/inet.h>
#include <bsm/libbsm.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <libproc.h>
#include <mach/mach.h>
#include <mach/task_special_ports.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/fileport.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CS_PROBE_MESSAGE 0x43534550
#define CS_PROBE_VERSION 1
#define CS_PROBE_WAIT_MS 3000
#define CS_PROBE_INTERFACE_LIMIT 1024

struct probe_message {
    mach_msg_header_t header;
    mach_msg_body_t body;
    mach_msg_port_descriptor_t file;
    uint32_t version;
    uint32_t port;
};
union probe_receive {
    mach_msg_header_t alignment;
    unsigned char bytes[sizeof(struct probe_message) + MAX_TRAILER_SIZE];
};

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
static int competitor(uint32_t address, uint16_t port, int reuse, int occupied) {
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
/* Private disposable child: this process never spawns another process. The
 * Rust harness dispatches only this one test. No production confinement claim. */
int codeswitch_fileport_probe_child(int malformed) {
    mach_port_t parent = MACH_PORT_NULL;
    if (task_get_bootstrap_port(mach_task_self(), &parent) != KERN_SUCCESS ||
        !MACH_PORT_VALID(parent)) return 1;
    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd < 0) return 2;
    int zero = 0;
    if (setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &zero, sizeof(zero)) != 0 ||
        setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &zero, sizeof(zero)) != 0 ||
        fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) { close(fd); return 3; }
    struct sockaddr_in endpoint = {0};
    endpoint.sin_len = sizeof(endpoint);
    endpoint.sin_family = AF_INET;
    endpoint.sin_addr.s_addr = htonl(INADDR_ANY);
    socklen_t size = sizeof(endpoint);
    if (bind(fd, (struct sockaddr *)&endpoint, sizeof(endpoint)) != 0 ||
        listen(fd, 1) != 0 || getsockname(fd, (struct sockaddr *)&endpoint, &size) != 0 ||
        size != sizeof(endpoint) || endpoint.sin_port == 0) { close(fd); return 4; }
    fileport_t file = FILEPORT_NULL;
    if (fileport_makeport(fd, &file) != 0) { close(fd); return 5; }
    struct probe_message message = {0};
    message.header.msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0) | MACH_MSGH_BITS_COMPLEX;
    message.header.msgh_size = sizeof(message);
    message.header.msgh_remote_port = parent;
    message.header.msgh_id = CS_PROBE_MESSAGE;
    message.body.msgh_descriptor_count = 1;
    message.file.name = file;
    message.file.disposition = MACH_MSG_TYPE_COPY_SEND;
    message.file.type = MACH_MSG_PORT_DESCRIPTOR;
    message.version = malformed ? CS_PROBE_VERSION + 1 : CS_PROBE_VERSION;
    message.port = ntohs(endpoint.sin_port);
    int result = mach_msg(&message.header, MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                          sizeof(message), 0, MACH_PORT_NULL, CS_PROBE_WAIT_MS,
                          MACH_PORT_NULL);
    if (result == KERN_SUCCESS) {
        uint64_t started = probe_ms();
        while (started != 0 && probe_ms() - started < CS_PROBE_WAIT_MS) {
            struct timespec delay = {0, 1000000};
            nanosleep(&delay, NULL);
        }
    }
    mach_port_deallocate(mach_task_self(), file);
    mach_port_deallocate(mach_task_self(), parent);
    close(fd);
    return result == KERN_SUCCESS ? 0 : 6;
}
static int stop_and_reap(pid_t *owned) {
    pid_t pid = *owned;
    if (pid <= 0) return 0;
    /* The successful posix_spawn created this exact unreaped child. It has not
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
/* The fixture owns exactly one receive right and, only after successful
 * MAKE_SEND, one local send reference. Drop the send reference before the
 * receive right so cleanup never adopts a dead-name right or destroys every
 * right sharing a name. Child copies are owned by the child until its reap. */
static int release_receiver(mach_port_t receiver, int has_send) {
    int ok = 1;
    if (has_send && mach_port_mod_refs(mach_task_self(), receiver,
                                     MACH_PORT_RIGHT_SEND, -1) != KERN_SUCCESS)
        ok = 0;
    if (mach_port_mod_refs(mach_task_self(), receiver,
                          MACH_PORT_RIGHT_RECEIVE, -1) != KERN_SUCCESS)
        ok = 0;
    return ok;
}
/* 0=helper death custody, 1=demonstrate capability, 2=malformed transfer refusal.
 * Return codes identify fixed fixture stages only, never raw process/socket IDs. */
int codeswitch_fileport_probe_parent(const char *executable, int mode) {
    if (executable == NULL || executable[0] != '/' || mode < 0 || mode > 2) return 10;
    uint32_t other = 0;
    if (!assigned_ipv4(&other)) return 11; /* unavailable is failure, not denial */
    mach_port_t receiver = MACH_PORT_NULL;
    if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &receiver) != KERN_SUCCESS)
        return 12;
    if (mach_port_insert_right(mach_task_self(), receiver, receiver, MACH_MSG_TYPE_MAKE_SEND) != KERN_SUCCESS) {
        return release_receiver(receiver, 0) ? 13 : 27;
    }
    posix_spawnattr_t attributes;
    posix_spawn_file_actions_t actions;
    if (posix_spawnattr_init(&attributes) != 0) {
        return release_receiver(receiver, 1) ? 14 : 27;
    }
    if (posix_spawn_file_actions_init(&actions) != 0) {
        posix_spawnattr_destroy(&attributes); return release_receiver(receiver, 1) ? 15 : 27;
    }
    int error = posix_spawnattr_setflags(&attributes, POSIX_SPAWN_CLOEXEC_DEFAULT);
    if (!error) error = posix_spawnattr_setspecialport_np(&attributes, receiver, TASK_BOOTSTRAP_PORT);
    for (int fd = 0; fd < 3 && !error; fd++)
        error = posix_spawn_file_actions_addopen(&actions, fd, "/dev/null", O_RDWR, 0);
    char *argv[] = {(char *)executable, "--exact",
        "ordinary_runtime_owner::endpoint_fileport_probe::tests::child_entry", "--nocapture", NULL};
    char *environment[] = {"CODESWITCH_ENDPOINT_FILEPORT_FIXTURE=child",
        mode == 2 ? "CODESWITCH_ENDPOINT_FILEPORT_MALFORMED=1" : "CODESWITCH_ENDPOINT_FILEPORT_MALFORMED=0", NULL};
    pid_t child = -1;
    if (!error) error = posix_spawn(&child, executable, &actions, &attributes, argv, environment);
    posix_spawn_file_actions_destroy(&actions);
    posix_spawnattr_destroy(&attributes);
    if (error) { return release_receiver(receiver, 1) ? 16 : 27; }
    union probe_receive buffer = {0};
    mach_msg_header_t *header = (mach_msg_header_t *)buffer.bytes;
    error = mach_msg(header, MACH_RCV_MSG | MACH_RCV_TIMEOUT | MACH_RCV_LARGE |
        MACH_RCV_TRAILER_TYPE(MACH_MSG_TRAILER_FORMAT_0) |
        MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT),
        0, sizeof(buffer), receiver, CS_PROBE_WAIT_MS, MACH_PORT_NULL);
    int result = 17;
    fileport_t held = FILEPORT_NULL;
    uint16_t port = 0;
    struct socket_fdinfo before, after;
    int reaped = 0;
    if (error != KERN_SUCCESS) {
        result = error == MACH_RCV_TIMED_OUT ? 31 : 33;
        if (error == MACH_RCV_TOO_LARGE) {
            /* RCV_LARGE returns only the required inline size here; no body or
             * sender is authenticated. Never resize, retry or accept this
             * message. Cleanup destroys the still-queued message and rights. */
            result = header->msgh_size == sizeof(struct probe_message) ? 44 : 45;
        }
        goto done;
    }
    /* Fixed stage diagnostics only: no raw message, process, port or socket
     * identifiers leave this disposable SDK probe. Assertions stay unchanged. */
    struct probe_message *message = (struct probe_message *)buffer.bytes;
    if (header->msgh_size != sizeof(*message)) { result = 34; goto destroy_message; }
    if (header->msgh_id != CS_PROBE_MESSAGE) { result = 35; goto destroy_message; }
    if (!(header->msgh_bits & MACH_MSGH_BITS_COMPLEX)) { result = 36; goto destroy_message; }
    if (message->body.msgh_descriptor_count != 1) { result = 37; goto destroy_message; }
    if (message->file.type != MACH_MSG_PORT_DESCRIPTOR) { result = 38; goto destroy_message; }
    if (message->file.disposition != MACH_MSG_TYPE_PORT_SEND) { result = 39; goto destroy_message; }
    if (message->port == 0 || message->port > 65535) { result = 40; goto destroy_message; }
    mach_msg_audit_trailer_t *trailer = (mach_msg_audit_trailer_t *)(buffer.bytes + round_msg(header->msgh_size));
    if (trailer->msgh_trailer_type != MACH_MSG_TRAILER_FORMAT_0) { result = 41; goto destroy_message; }
    if (trailer->msgh_trailer_size < sizeof(*trailer)) { result = 42; goto destroy_message; }
    if (audit_token_to_pid(trailer->msgh_audit) != child) { result = 43; goto destroy_message; }
    if (mode == 2) {
        result = message->version != CS_PROBE_VERSION ? 0 : 18;
        goto destroy_message;
    }
    if (message->version != CS_PROBE_VERSION) goto destroy_message;
    held = message->file.name;
    message->file.name = MACH_PORT_NULL;
    port = (uint16_t)message->port;
    if (!inspect_fileport(held, port, &before)) { result = 19; goto done; }
    reaped = stop_and_reap(&child);
    if (!reaped) { result = 20; goto done; }
    if (!inspect_fileport(held, port, &after) || !same_socket(&before, &after)) { result = 21; goto done; }
    for (int reuse = 0; reuse <= 1; reuse++) {
        if (!competitor(htonl(INADDR_ANY), port, reuse, 1) ||
            !competitor(htonl(INADDR_LOOPBACK), port, reuse, 1) ||
            !competitor(other, port, reuse, 1)) { result = 22; goto done; }
    }
    if (mode == 1) {
        /* Negative design evidence: a provider-held ordinary send right is a
         * socket capability, NOT an inert or non-droppable lifetime token. */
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
    mach_port_deallocate(mach_task_self(), held);
    held = FILEPORT_NULL;
    result = 0;
    for (int reuse = 0; reuse <= 1; reuse++)
        if (!competitor(htonl(INADDR_ANY), port, reuse, 0) ||
            !competitor(htonl(INADDR_LOOPBACK), port, reuse, 0) ||
            !competitor(other, port, reuse, 0)) result = 25;
    goto done;
destroy_message:
    mach_msg_destroy(header);
done:
    if (child > 0 && !stop_and_reap(&child) && result == 0) result = 26;
    if (MACH_PORT_VALID(held)) mach_port_deallocate(mach_task_self(), held);
    if (!release_receiver(receiver, 1) && result == 0) result = 27;
    return result;
}
