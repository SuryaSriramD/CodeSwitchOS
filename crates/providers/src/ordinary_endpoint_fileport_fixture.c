/* Standalone disposable C fixture only. Never linked as a production helper.
 * The parent keeps normal bootstrap. launchd creates a private subset, whose
 * sole registered name is visible only there; the child exec inherits that
 * actual namespace. No runtime registered slot or homemade bootstrap is used.
 * This is NOT official-runtime inheritance or containment evidence.
 * No provider/credential/external network/DNS/host configuration is used. */
#include <arpa/inet.h>
#include <bsm/libbsm.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <libproc.h>
#include <mach/mach.h>
#include <mach/notify.h>
#include <mach/mig_errors.h>
#include <servers/bootstrap.h>
#include <spawn.h>
#include <stddef.h>
#include <signal.h>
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
/* Fresh standalone C exec, after lookup in its actual private namespace. */
static int fileport_child(mach_port_t parent, int malformed) {
    if (!MACH_PORT_VALID(parent)) return 1;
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
/* Read-only fixed stage observation after the original receive timeout. Keep
 * the successful spawn's unreaped child owned by stop_and_reap; no identities,
 * raw Mach errors, extra waiting or replacement child are introduced. */
static int timeout_child_stage(pid_t child) {
    siginfo_t info = {0};
    if (waitid(P_PID, (id_t)child, &info, WEXITED | WNOHANG | WNOWAIT) != 0)
        return 91;
    if (info.si_pid == 0) return 80;
    if (info.si_pid != child || info.si_code != CLD_EXITED) return 89;
    if (info.si_status >= 1 && info.si_status <= 6) return 80 + info.si_status;
    if (info.si_status == 49) return 87;
    if (info.si_status == 50) return 88; /* Historical combined stage. */
    if (info.si_status >= 53 && info.si_status <= 56) return info.si_status + 39;
    if (info.si_status == 75) return 96;
    if (info.si_status == 76) return 97;
    return 90;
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
/* Fixed SDK observation only; this executable never creates a thread. */
static int single_threaded(void) {
    struct proc_taskinfo info = {0};
    return proc_pidinfo(getpid(), PROC_PIDTASKINFO, 0, &info, sizeof(info)) == sizeof(info) &&
           info.pti_threadnum == 1;
}
/* Only these SDK calls use the deprecated, but still public, subset protocol.
 * Failure is a probe failure; no root/per-user/global registration fallback is
 * selected by this fixture. The same-name normal-namespace control must fail. */
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static kern_return_t private_subset(mach_port_t normal, mach_port_t requestor,
                                    mach_port_t *subset) {
    return bootstrap_subset(normal, requestor, subset);
}
static kern_return_t private_register(mach_port_t subset, name_t name,
                                      mach_port_t receiver) {
    return bootstrap_register(subset, name, receiver);
}
#pragma clang diagnostic pop

#define CS_PROBE_SERVICE_PREFIX "org.codeswitch.disposable.fileport."
#define CS_PROBE_RANDOM_BYTES 16
static int service_name_valid(const char *name) {
    size_t prefix = sizeof(CS_PROBE_SERVICE_PREFIX) - 1;
    if (strnlen(name, BOOTSTRAP_MAX_NAME_LEN) != prefix + 2 * CS_PROBE_RANDOM_BYTES ||
        strncmp(name, CS_PROBE_SERVICE_PREFIX, prefix) != 0) return 0;
    for (size_t i = prefix; i < prefix + 2 * CS_PROBE_RANDOM_BYTES; i++)
        if (!((name[i] >= '0' && name[i] <= '9') || (name[i] >= 'a' && name[i] <= 'f')))
            return 0;
    return 1;
}
static void service_name(name_t name) {
    unsigned char bytes[CS_PROBE_RANDOM_BYTES];
    arc4random_buf(bytes, sizeof(bytes));
    memcpy(name, CS_PROBE_SERVICE_PREFIX, sizeof(CS_PROBE_SERVICE_PREFIX));
    size_t offset = sizeof(CS_PROBE_SERVICE_PREFIX) - 1;
    for (size_t i = 0; i < sizeof(bytes); i++) {
        name[offset++] = "0123456789abcdef"[bytes[i] >> 4];
        name[offset++] = "0123456789abcdef"[bytes[i] & 15];
    }
    name[offset] = '\0';
}
static int absent_from_normal(mach_port_t normal, const name_t name) {
    mach_port_t found = MACH_PORT_NULL;
    kern_return_t result = bootstrap_look_up(normal, name, &found);
    if (MACH_PORT_VALID(found)) mach_port_deallocate(mach_task_self(), found);
    return result == BOOTSTRAP_UNKNOWN_SERVICE && found == MACH_PORT_NULL;
}
struct private_namespace {
    mach_port_t normal;
    mach_port_t subset;
    mach_port_t requestor;
    mach_port_t notification;
    int requestor_send;
    int armed;
};
/* Destroy the original requestor and require the exact subset's dead-name
 * notification within the unchanged bound. Only the kernel received a send-once
 * right to notification. The original subset name remains retained until then.
 * Notification adds one dead-name uref to the original send/dead-name uref. */
static int close_namespace(struct private_namespace *ns) {
    int result = 0;
    if (MACH_PORT_VALID(ns->requestor)) {
        if (!release_receiver(ns->requestor, ns->requestor_send)) result = 69;
        ns->requestor = MACH_PORT_NULL;
    }
    if (ns->armed) {
        union {
            mach_msg_header_t alignment;
            unsigned char bytes[sizeof(mach_dead_name_notification_t) + MAX_TRAILER_SIZE];
        } buffer = {0};
        mach_dead_name_notification_t *notice = (mach_dead_name_notification_t *)buffer.bytes;
        kern_return_t received = mach_msg(&notice->not_header, MACH_RCV_MSG | MACH_RCV_TIMEOUT,
            0, sizeof(buffer), ns->notification, CS_PROBE_WAIT_MS, MACH_PORT_NULL);
        mach_port_type_t type = 0;
        mach_port_urefs_t refs = 0;
        int exact = received == KERN_SUCCESS &&
            notice->not_header.msgh_size == offsetof(mach_dead_name_notification_t, trailer) &&
            notice->not_header.msgh_id == MACH_NOTIFY_DEAD_NAME &&
            !(notice->not_header.msgh_bits & MACH_MSGH_BITS_COMPLEX) &&
            notice->not_header.msgh_local_port == ns->notification &&
            notice->not_port == ns->subset &&
            mach_port_type(mach_task_self(), ns->subset, &type) == KERN_SUCCESS &&
            type == MACH_PORT_TYPE_DEAD_NAME &&
            mach_port_get_refs(mach_task_self(), ns->subset, MACH_PORT_RIGHT_DEAD_NAME, &refs) == KERN_SUCCESS &&
            refs == 2;
        if (!exact && result == 0) result = 70;
        if (received == KERN_SUCCESS) mach_msg_destroy(&notice->not_header);
        if (exact) {
            if (mach_port_mod_refs(mach_task_self(), ns->subset,
                                  MACH_PORT_RIGHT_DEAD_NAME, -2) != KERN_SUCCESS && result == 0)
                result = 71;
            ns->subset = MACH_PORT_NULL;
        }
    }
    if (MACH_PORT_VALID(ns->subset)) {
        if (mach_port_deallocate(mach_task_self(), ns->subset) != KERN_SUCCESS && result == 0)
            result = 71;
        ns->subset = MACH_PORT_NULL;
    }
    if (MACH_PORT_VALID(ns->notification)) {
        if (!release_receiver(ns->notification, 0) && result == 0) result = 72;
        ns->notification = MACH_PORT_NULL;
    }
    if (MACH_PORT_VALID(ns->normal)) {
        if (mach_port_deallocate(mach_task_self(), ns->normal) != KERN_SUCCESS && result == 0)
            result = 73;
        ns->normal = MACH_PORT_NULL;
    }
    return result;
}
static int open_namespace(struct private_namespace *ns, mach_port_t receiver,
                           name_t name) {
    if (task_get_bootstrap_port(mach_task_self(), &ns->normal) != KERN_SUCCESS ||
        !MACH_PORT_VALID(ns->normal)) return 14;
    if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &ns->requestor) != KERN_SUCCESS)
        return 15;
    if (mach_port_insert_right(mach_task_self(), ns->requestor, ns->requestor,
                              MACH_MSG_TYPE_MAKE_SEND) != KERN_SUCCESS) return 15;
    ns->requestor_send = 1;
    mach_port_t created = MACH_PORT_NULL;
    kern_return_t subset_result = private_subset(ns->normal, ns->requestor, &created);
    if (subset_result != KERN_SUCCESS) {
        /* Fixed classes only. Do not adopt an output right after a failed RPC,
         * redirect, retry, or register against the original normal namespace. */
        if (subset_result == BOOTSTRAP_NOT_PRIVILEGED) return 98;
        if (subset_result == MACH_SEND_INVALID_DEST) return 102;
        if (subset_result == MIG_BAD_ID) return 103;
        if (subset_result == KERN_NOT_SUPPORTED) return 104;
        if (subset_result == KERN_NO_ACCESS || subset_result == KERN_PROTECTION_FAILURE) return 105;
        return 99;
    }
    if (!MACH_PORT_VALID(created)) return 100;
    ns->subset = created; /* Successful RPC supplies this exact owned send ref. */
    if (ns->subset == ns->normal) return 101;
    if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &ns->notification) != KERN_SUCCESS)
        return 28;
    mach_port_t previous = MACH_PORT_NULL;
    if (mach_port_request_notification(mach_task_self(), ns->subset, MACH_NOTIFY_DEAD_NAME,
            1, ns->notification, MACH_MSG_TYPE_MAKE_SEND_ONCE, &previous) != KERN_SUCCESS)
        return 28;
    ns->armed = 1;
    if (MACH_PORT_VALID(previous)) {
        mach_port_deallocate(mach_task_self(), previous);
        return 28;
    }
    /* Require a real child namespace with this exact normal namespace as its
     * parent before any registration. The published launchd registration
     * redirect branch applies only to a manager without a parent. */
    mach_port_t parent = MACH_PORT_NULL;
    kern_return_t parent_result = bootstrap_parent(ns->subset, &parent);
    int child_namespace = parent_result == KERN_SUCCESS && parent == ns->normal;
    if (MACH_PORT_VALID(parent)) mach_port_deallocate(mach_task_self(), parent);
    if (!child_namespace) return 77;
    service_name(name);
    if (!absent_from_normal(ns->normal, name)) return 29;
    if (private_register(ns->subset, name, receiver) != KERN_SUCCESS) return 30;
    if (!absent_from_normal(ns->normal, name)) return 29;
    mach_port_t found = MACH_PORT_NULL;
    kern_return_t lookup = bootstrap_look_up(ns->subset, name, &found);
    int exact = lookup == KERN_SUCCESS && found == receiver;
    if (MACH_PORT_VALID(found)) mach_port_deallocate(mach_task_self(), found);
    return exact ? 0 : 57;
}
static int spawn_child(const char *executable, mach_port_t subset,
                        const name_t name, int mode, pid_t *child) {
    posix_spawnattr_t attributes;
    posix_spawn_file_actions_t actions;
    if (posix_spawnattr_init(&attributes) != 0) return 58;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        posix_spawnattr_destroy(&attributes);
        return 58;
    }
    int error = posix_spawnattr_setflags(&attributes, POSIX_SPAWN_CLOEXEC_DEFAULT);
    if (!error) error = posix_spawnattr_setspecialport_np(&attributes, subset, TASK_BOOTSTRAP_PORT);
    /* Child inherits no parent descriptors. Its standard descriptors are fresh
     * /dev/null opens. It stays in the outer fixture's owned process group. */
    for (int fd = 0; fd < 3 && !error; fd++)
        error = posix_spawn_file_actions_addopen(&actions, fd, "/dev/null", O_RDWR, 0);
    char selected[] = {(char)('0' + mode), '\0'};
    char *argv[] = {(char *)executable, "--fileport-child", selected, (char *)name, NULL};
    char *environment[] = {NULL};
    if (!error) error = posix_spawn(child, executable, &actions, &attributes, argv, environment);
    posix_spawn_file_actions_destroy(&actions);
    posix_spawnattr_destroy(&attributes);
    return error ? 59 : 0;
}
/* 0=helper death custody, 1=demonstrate capability, 2=malformed transfer refusal.
 * Return codes identify fixed fixture stages only, never raw process/socket IDs. */
static int fileport_parent(const char *executable, int mode) {
    if (mode < 0 || mode > 2 || !single_threaded()) return 10;
    uint32_t other = 0;
    if (!assigned_ipv4(&other)) return 11;
    mach_port_t receiver = MACH_PORT_NULL;
    if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &receiver) != KERN_SUCCESS)
        return 12;
    if (mach_port_insert_right(mach_task_self(), receiver, receiver, MACH_MSG_TYPE_MAKE_SEND) != KERN_SUCCESS)
        return release_receiver(receiver, 0) ? 13 : 27;
    struct private_namespace ns = {0};
    name_t name = {0};
    pid_t child = -1;
    int setup = open_namespace(&ns, receiver, name);
    if (!setup) setup = spawn_child(executable, ns.subset, name, mode, &child);
    if (setup) {
        if (child > 0) (void)stop_and_reap(&child);
        (void)close_namespace(&ns);
        (void)release_receiver(receiver, 1);
        return setup; /* Original failure is never replaced with success. */
    }
    mach_port_t current = MACH_PORT_NULL;
    int normal_unchanged = task_get_bootstrap_port(mach_task_self(), &current) == KERN_SUCCESS &&
        current == ns.normal;
    if (MACH_PORT_VALID(current)) mach_port_deallocate(mach_task_self(), current);
    if (!normal_unchanged) {
        (void)stop_and_reap(&child);
        (void)close_namespace(&ns);
        (void)release_receiver(receiver, 1);
        return 74;
    }
    union probe_receive buffer = {0};
    mach_msg_header_t *header = (mach_msg_header_t *)buffer.bytes;
    int error = mach_msg(header, MACH_RCV_MSG | MACH_RCV_TIMEOUT | MACH_RCV_LARGE |
        MACH_RCV_TRAILER_TYPE(MACH_MSG_TRAILER_FORMAT_0) |
        MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT),
        0, sizeof(buffer), receiver, CS_PROBE_WAIT_MS, MACH_PORT_NULL);
    int result = 17;
    fileport_t held = FILEPORT_NULL;
    uint16_t port = 0;
    struct socket_fdinfo before, after;
    int reaped = 0;
    if (error != KERN_SUCCESS) {
        result = error == MACH_RCV_TIMED_OUT ? timeout_child_stage(child) : 33;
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
    if (!absent_from_normal(ns.normal, name) && result == 0) result = 29;
    int closed = close_namespace(&ns);
    if (closed && result == 0) result = closed;
    if (!release_receiver(receiver, 1) && result == 0) result = 27;
    return result;
}

int main(int argc, char **argv) {
    /* Only the build-owned absolute executable, one fixed mode, and a freshly
     * generated name are passed. No raw Mach names or descriptors cross argv. */
    if (argc < 2 || argv[0][0] != '/') return 52;
    if (argc == 4 && strcmp(argv[1], "--fileport-child") == 0) {
        if (argv[2][0] < '0' || argv[2][0] > '2' || argv[2][1] != '\0' ||
            !service_name_valid(argv[3]) || !single_threaded()) return 75;
        mach_port_t actual = MACH_PORT_NULL, parent = MACH_PORT_NULL;
        if (task_get_bootstrap_port(mach_task_self(), &actual) != KERN_SUCCESS ||
            !MACH_PORT_VALID(actual)) return 75;
        kern_return_t lookup = bootstrap_look_up(actual, argv[3], &parent);
        mach_port_deallocate(mach_task_self(), actual);
        if (lookup != KERN_SUCCESS || !MACH_PORT_VALID(parent)) return 76;
        return fileport_child(parent, argv[2][0] == '2');
    }
    if (argc != 2 || argv[1][0] < '0' || argv[1][0] > '2' || argv[1][1] != '\0') return 52;
    return fileport_parent(argv[0], argv[1][0] - '0');
}
