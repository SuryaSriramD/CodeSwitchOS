/* SDK-typed observations only. No socket/process adoption, launch, logging or
 * credential reads. Kernel identifiers stay within the native Rust owner. */
#include <arpa/inet.h>
#include <libproc.h>
#include <netinet/in.h>
#include <stdint.h>
#include <string.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <time.h>

#define CS_FD_LIMIT 1024
#define CS_BUDGET_NS 100000000ULL

struct cs_peer_query {
    uint32_t client_address;
    uint32_t server_address;
    uint16_t client_port;
    uint16_t server_port;
};
struct cs_peer_proof {
    uint64_t birth_seconds;
    uint64_t birth_microseconds;
    uint64_t socket;
    uint64_t pcb;
    uint64_t generation;
    uint64_t tcp;
    int32_t fd;
    uint32_t reserved;
};

static uint64_t now_ns(void) {
    struct timespec value;
    if (clock_gettime(CLOCK_MONOTONIC, &value) != 0 || value.tv_sec < 0 ||
        value.tv_nsec < 0) return 0;
    return (uint64_t)value.tv_sec * 1000000000ULL + (uint64_t)value.tv_nsec;
}
static int within(uint64_t start) {
    uint64_t now = now_ns();
    return start != 0 && now >= start && now - start < CS_BUDGET_NS;
}
static int valid_query(int pid, const struct cs_peer_query *query) {
    return pid > 1 && query != NULL &&
        query->client_address == 0x7f000001U &&
        query->server_address == 0x7f000001U &&
        query->client_port != 0 && query->server_port != 0;
}
static int birth(int pid, uint64_t start, struct proc_bsdinfo *value) {
    memset(value, 0, sizeof(*value));
    return within(start) &&
        proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, value, sizeof(*value)) == sizeof(*value) &&
        within(start) && value->pbi_pid == (uint32_t)pid &&
        value->pbi_start_tvsec != 0 && value->pbi_start_tvusec < 1000000ULL;
}
static int socket_at(int pid, int fd, uint64_t start, struct socket_fdinfo *value) {
    memset(value, 0, sizeof(*value));
    return fd >= 0 && within(start) &&
        proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, value, sizeof(*value)) == sizeof(*value) &&
        within(start);
}
static int matches(const struct socket_fdinfo *value, const struct cs_peer_query *query) {
    const struct socket_info *socket = &value->psi;
    const struct tcp_sockinfo *tcp = &socket->soi_proto.pri_tcp;
    const struct in_sockinfo *ip = &tcp->tcpsi_ini;
    return socket->soi_family == AF_INET && socket->soi_type == SOCK_STREAM &&
        socket->soi_protocol == IPPROTO_TCP && socket->soi_kind == SOCKINFO_TCP &&
        tcp->tcpsi_state == TSI_S_ESTABLISHED && ip->insi_vflag == INI_IPV4 &&
        ntohl(ip->insi_laddr.ina_46.i46a_addr4.s_addr) == query->client_address &&
        ntohl(ip->insi_faddr.ina_46.i46a_addr4.s_addr) == query->server_address &&
        ntohs((uint16_t)ip->insi_lport) == query->client_port &&
        ntohs((uint16_t)ip->insi_fport) == query->server_port &&
        socket->soi_so != 0 && socket->soi_pcb != 0 &&
        tcp->tcpsi_tp != 0 && ip->insi_gencnt != 0;
}
static struct cs_peer_proof proof(const struct proc_bsdinfo *birth_value, int fd,
                                  const struct socket_fdinfo *value) {
    struct cs_peer_proof result = {0};
    result.birth_seconds = birth_value->pbi_start_tvsec;
    result.birth_microseconds = birth_value->pbi_start_tvusec;
    result.socket = value->psi.soi_so;
    result.pcb = value->psi.soi_pcb;
    result.generation = value->psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt;
    result.tcp = value->psi.soi_proto.pri_tcp.tcpsi_tp;
    result.fd = fd;
    return result;
}
static int same(const struct cs_peer_proof *left, const struct cs_peer_proof *right) {
    return left->birth_seconds == right->birth_seconds &&
        left->birth_microseconds == right->birth_microseconds &&
        left->socket == right->socket && left->pcb == right->pcb &&
        left->generation == right->generation && left->tcp == right->tcp &&
        left->fd == right->fd && left->reserved == 0 && right->reserved == 0;
}
static int fd_list(int pid, uint64_t start, struct proc_fdinfo *values) {
    /* One spare entry detects overflow. A complete bounded snapshot is required;
     * reported size/copy races, empty/short/malformed lists are never success. */
    const int capacity = (CS_FD_LIMIT + 1) * (int)sizeof(*values);
    /* The null-buffer API is an allocation hint (including spare slots), not
     * an exact count. Use one fixed limit+1 copy and refuse a full buffer. */
    if (!within(start)) return -1;
    memset(values, 0, (size_t)capacity);
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, values, capacity);
    if (!within(start) || bytes <= 0 || bytes >= capacity ||
        bytes % sizeof(*values) != 0) return -1;
    int count = bytes / (int)sizeof(*values);
    /* SDK enumeration order is not authority. Sort the fixed small snapshot. */
    for (int i = 0; i < count; ++i) {
        if (values[i].proc_fd < 0 || !within(start)) return -1;
        for (int j = i; j > 0 && values[j].proc_fd < values[j - 1].proc_fd; --j) {
            struct proc_fdinfo old = values[j]; values[j] = values[j - 1]; values[j - 1] = old;
        }
    }
    for (int i = 1; i < count; ++i)
        if (values[i - 1].proc_fd == values[i].proc_fd) return -1;
    return count;
}

int codeswitch_original_tcp_capture(int pid, const struct cs_peer_query *query,
                                   struct cs_peer_proof *output) {
    if (output == NULL) return -1;
    memset(output, 0, sizeof(*output));
    if (!valid_query(pid, query)) return -1;
    uint64_t start = now_ns();
    struct proc_bsdinfo before, after;
    struct proc_fdinfo first[CS_FD_LIMIT + 1], second[CS_FD_LIMIT + 1];
    struct cs_peer_proof selected = {0};
    if (!birth(pid, start, &before)) return -1;
    int count = fd_list(pid, start, first);
    if (count <= 0) return -1;
    int found = 0;
    for (int i = 0; i < count; ++i) {
        if (!within(start)) return -1;
        if (first[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo socket;
        if (!socket_at(pid, first[i].proc_fd, start, &socket)) return -1;
        if (matches(&socket, query)) {
            if (++found != 1) return -1;
            selected = proof(&before, first[i].proc_fd, &socket);
        }
    }
    if (found != 1 || fd_list(pid, start, second) != count) return -1;
    for (int i = 0; i < count; ++i)
        if (first[i].proc_fd != second[i].proc_fd ||
            first[i].proc_fdtype != second[i].proc_fdtype) return -1;
    struct socket_fdinfo socket;
    if (!birth(pid, start, &after) || !socket_at(pid, selected.fd, start, &socket) ||
        !matches(&socket, query)) return -1;
    struct cs_peer_proof final = proof(&after, selected.fd, &socket);
    if (!same(&selected, &final) || !within(start)) return -1;
    *output = final;
    return 0;
}

int codeswitch_original_tcp_revalidate(int pid, const struct cs_peer_query *query,
                                      const struct cs_peer_proof *expected) {
    if (!valid_query(pid, query) || expected == NULL || expected->fd < 0 ||
        expected->reserved != 0) return -1;
    uint64_t start = now_ns();
    struct proc_bsdinfo before, after;
    struct socket_fdinfo socket;
    if (!birth(pid, start, &before) || !socket_at(pid, expected->fd, start, &socket) ||
        !matches(&socket, query) || !birth(pid, start, &after)) return -1;
    struct cs_peer_proof first = proof(&before, expected->fd, &socket);
    struct cs_peer_proof final = proof(&after, expected->fd, &socket);
    return same(expected, &first) && same(expected, &final) && within(start) ? 0 : -1;
}

/* Captured once with the actual just-created retained owner, before metadata or
 * caller exposure. Failure leaves peer qualification unavailable. */
int codeswitch_original_process_birth(int pid, uint64_t output[2]) {
    if (output == NULL || pid <= 1) return -1;
    output[0] = 0; output[1] = 0;
    uint64_t start = now_ns();
    struct proc_bsdinfo first, second;
    if (!birth(pid, start, &first) || !birth(pid, start, &second) ||
        first.pbi_start_tvsec != second.pbi_start_tvsec ||
        first.pbi_start_tvusec != second.pbi_start_tvusec || !within(start)) return -1;
    output[0] = first.pbi_start_tvsec;
    output[1] = first.pbi_start_tvusec;
    return 0;
}
