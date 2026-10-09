/* Standalone disposable C fixture only. Never linked as a production helper.
 * Normal bootstrap is untouched. Registered-port changes occur only inside
 * this single-threaded process, around its one fork without subsequent exec.
 * This is NOT official-runtime post-exec inheritance or containment evidence.
 * No provider/credential/external network/DNS/host configuration is used. */
#include <arpa/inet.h>
#include <bsm/libbsm.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <libproc.h>
#include <mach/mach.h>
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
/* Direct C child after fork: no exec, framework/test harness or new threads. */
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
    /* The successful fork created this exact unreaped child. It has not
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
 * the successful fork's unreaped child owned by stop_and_reap; no identities,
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
static void release_registered(mach_port_t ports[MACH_PORTS_SLOTS_USED]) {
    for (unsigned i = 0; i < MACH_PORTS_SLOTS_USED; i++) {
        if (MACH_PORT_VALID(ports[i])) mach_port_deallocate(mach_task_self(), ports[i]);
        ports[i] = MACH_PORT_NULL;
    }
}
static int lookup_registered(mach_port_t out[MACH_PORTS_SLOTS_USED]) {
    mach_port_array_t ports = NULL;
    mach_msg_type_number_t count = 0;
    if (mach_ports_lookup(mach_task_self(), &ports, &count) != KERN_SUCCESS) return 0;
    // The fixed SDK/kernel contract has exactly three slots. Unexpected
    // cardinality is never traversed or used; process teardown owns any stray
    // rights after this hard failure.
    if (count > MACH_PORTS_SLOTS_USED) {
        if (ports != NULL) vm_deallocate(mach_task_self(), (vm_address_t)ports,
                                        (vm_size_t)count * sizeof(*ports));
        return 0;
    }
    int ok = count == MACH_PORTS_SLOTS_USED && ports != NULL;
    if (ports == NULL) return 0;
    for (unsigned i = 0; i < count; i++) {
        if (ok) {
            out[i] = ports[i];
            if (ports[i] == MACH_PORT_DEAD) ok = 0;
        } else if (MACH_PORT_VALID(ports[i])) {
            mach_port_deallocate(mach_task_self(), ports[i]);
        }
    }
    if (ports != NULL && vm_deallocate(mach_task_self(), (vm_address_t)ports,
                                       count * sizeof(*ports)) != KERN_SUCCESS) ok = 0;
    if (!ok) release_registered(out);
    return ok;
}
/* Fixed distinctions only. The parent keeps its existing boolean contract;
 * the child reports which identical operation failed, without a retry. */
static int set_registered_stage(mach_port_t ports[MACH_PORTS_SLOTS_USED]) {
    if (mach_ports_register(mach_task_self(), ports, MACH_PORTS_SLOTS_USED) != KERN_SUCCESS)
        return 1;
    mach_port_t observed[MACH_PORTS_SLOTS_USED] = {0};
    if (!lookup_registered(observed)) return 2;
    int same = memcmp(observed, ports, sizeof(observed)) == 0;
    release_registered(observed);
    return same ? 0 : 3;
}
static int set_registered(mach_port_t ports[MACH_PORTS_SLOTS_USED]) {
    return set_registered_stage(ports) == 0;
}
/* 0=helper death custody, 1=demonstrate capability, 2=malformed transfer refusal.
 * Return codes identify fixed fixture stages only, never raw process/socket IDs. */
static int fileport_parent(int mode) {
    if (mode < 0 || mode > 2 || !single_threaded()) return 10;
    uint32_t other = 0;
    if (!assigned_ipv4(&other)) return 11;
    mach_port_t receiver = MACH_PORT_NULL;
    if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &receiver) != KERN_SUCCESS)
        return 12;
    if (mach_port_insert_right(mach_task_self(), receiver, receiver, MACH_MSG_TYPE_MAKE_SEND) != KERN_SUCCESS)
        return release_receiver(receiver, 0) ? 13 : 27;
    mach_port_t saved[MACH_PORTS_SLOTS_USED] = {0};
    if (!lookup_registered(saved))
        return release_receiver(receiver, 1) ? 46 : 27;
    /* Every slot has runtime meaning; never overwrite one already occupied.
     * The selected historical service slot exists only for this controlled C
     * fork and is restored before any actual fixture socket work. */
    if (saved[SERVICE_SLOT] != MACH_PORT_NULL || !single_threaded()) {
        release_registered(saved);
        return release_receiver(receiver, 1) ? 47 : 27;
    }
    mach_port_t temporary[MACH_PORTS_SLOTS_USED];
    memcpy(temporary, saved, sizeof(temporary));
    temporary[SERVICE_SLOT] = receiver;
    if (!set_registered(temporary)) {
        (void)set_registered(saved);
        release_registered(saved);
        return release_receiver(receiver, 1) ? 48 : 27;
    }
    pid_t child = fork();
    if (child == 0) {
        /* Only lookup results are child-local Mach names. Never use the
         * parent's copied numeric names as rights in this new IPC space. */
        mach_port_t inherited[MACH_PORTS_SLOTS_USED] = {0};
        if (!single_threaded() || !lookup_registered(inherited)) _exit(49);
        mach_port_t parent = inherited[SERVICE_SLOT];
        inherited[SERVICE_SLOT] = MACH_PORT_NULL;
        int restored = MACH_PORT_VALID(parent) ? set_registered_stage(inherited) : -1;
        release_registered(inherited);
        if (restored != 0) _exit(restored < 0 ? 53 : 53 + restored);
        _exit(fileport_child(parent, mode == 2));
    }
    int restored = set_registered(saved);
    release_registered(saved);
    if (child < 0 || !restored) {
        if (child > 0) (void)stop_and_reap(&child);
        return release_receiver(receiver, 1) ? 51 : 27;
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
    if (!release_receiver(receiver, 1) && result == 0) result = 27;
    return result;
}

int main(int argc, char **argv) {
    /* The outer SDK launcher supplies only 0/1/2 and leaves bootstrap normal.
     * A missing/extra mode is a fixture failure, never a no-op passing test. */
    if (argc != 2 || argv[1][0] < '0' || argv[1][0] > '2' || argv[1][1] != '\0') return 52;
    return fileport_parent(argv[1][0] - '0');
}
