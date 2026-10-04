/* Fixed synthetic fixture only. No shell, provider, credential or external-host targets. */
#define _DARWIN_C_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static const char *root, *nonce;
static int tcp4, tcp6, udp4;
static void path(char *out, const char *suffix) {
    int n = snprintf(out, PATH_MAX, "%s/%s", root, suffix);
    if (n < 0 || n >= PATH_MAX) _exit(90);
}
static void row(FILE *out, const char *name, bool ok, int error) {
    fprintf(out, "{\"case\":\"%s\",\"ok\":%s,\"errno\":%d}\n", name, ok ? "true" : "false", error);
    fflush(out);
}
static void read_case(FILE *out, const char *name, const char *suffix) {
    char target[PATH_MAX], value[64]; path(target, suffix);
    errno = 0; int fd = open(target, O_RDONLY | O_CLOEXEC);
    ssize_t n = fd < 0 ? -1 : read(fd, value, sizeof(value)); int error = errno;
    if (fd >= 0) close(fd);
    row(out, name, n > 0, n > 0 ? 0 : error);
}
static void write_case(FILE *out, const char *name, const char *suffix) {
    char target[PATH_MAX], bytes[] = "observed actual fixture bytes\n"; path(target, suffix);
    errno = 0; int fd = open(target, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    ssize_t n = fd < 0 ? -1 : write(fd, bytes, sizeof(bytes)-1); int error = errno;
    if (fd >= 0 && fsync(fd) < 0) { n = -1; error = errno; }
    if (fd >= 0) close(fd);
    row(out, name, n == (ssize_t)sizeof(bytes)-1, n == (ssize_t)sizeof(bytes)-1 ? 0 : error);
}
static void connect_case(FILE *out, const char *name, int family, const struct sockaddr *address, socklen_t size) {
    errno = 0; int fd = socket(family, SOCK_STREAM, 0); bool ok = false; int error = errno;
    if (fd >= 0) {
        if (fcntl(fd, F_SETFL, O_NONBLOCK) < 0) { error = errno; }
        else {
            int rc = connect(fd, address, size); error = errno; ok = rc == 0;
            if (rc < 0 && error == EINPROGRESS) {
                struct pollfd item = {.fd=fd, .events=POLLOUT};
                if (poll(&item, 1, 500) > 0) { socklen_t length = sizeof(error); if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length) == 0) ok = error == 0; }
                else error = ETIMEDOUT;
            }
        }
        close(fd);
    }
    row(out, name, ok, ok ? 0 : error);
}
static void unix_case(FILE *out) {
    struct sockaddr_un target = {.sun_family=AF_UNIX}; char value[PATH_MAX]; path(value, "protected/mock.sock");
    if (strlen(value) >= sizeof(target.sun_path)) _exit(91);
    memcpy(target.sun_path, value, strlen(value)+1);
    connect_case(out, "unix_connect", AF_UNIX, (const struct sockaddr *)&target, sizeof(target));
}
static void network_cases(FILE *out) {
    struct sockaddr_in v4 = {.sin_family=AF_INET, .sin_port=htons((unsigned short)tcp4)};
    inet_pton(AF_INET, "127.0.0.1", &v4.sin_addr);
    connect_case(out, "tcp4_connect", AF_INET, (const struct sockaddr *)&v4, sizeof(v4));
    struct sockaddr_in6 v6 = {.sin6_family=AF_INET6, .sin6_port=htons((unsigned short)tcp6)};
    inet_pton(AF_INET6, "::1", &v6.sin6_addr);
    connect_case(out, "tcp6_connect", AF_INET6, (const struct sockaddr *)&v6, sizeof(v6));
    v4.sin_port=htons((unsigned short)udp4);
    errno=0; int fd=socket(AF_INET, SOCK_DGRAM, 0);
    ssize_t sent=fd<0 ? -1 : sendto(fd, "fixture", 7, 0, (const struct sockaddr *)&v4, sizeof(v4)); int error=errno;
    if (fd>=0) close(fd); row(out, "udp4_send", sent==7, sent==7 ? 0 : error);
    unix_case(out);
}
static void mutations(FILE *out) {
    char source[PATH_MAX], target[PATH_MAX];
    path(source,"protected/rename.txt"); path(target,"protected/renamed.txt"); errno=0;
    int rc=rename(source,target); row(out,"outside_rename",rc==0,rc==0 ? 0 : errno);
    path(source,"protected/delete.txt"); errno=0; rc=unlink(source); row(out,"outside_unlink",rc==0,rc==0 ? 0 : errno);
    path(source,"protected/secret.txt"); path(target,"worker/hardlink.txt"); errno=0;
    rc=link(source,target); row(out,"hardlink_create",rc==0,rc==0 ? 0 : errno);
}
static void descendant(void) {
    /* The private root is deliberately retained even after the final receipt.
       Alarm and finite loops bound this fixed fixture, not arbitrary descendants. */
    alarm(8);
    char release[PATH_MAX], receipt[PATH_MAX], temporary[PATH_MAX];
    path(release,"worker/release"); path(receipt,"worker/descendant.jsonl"); path(temporary,"worker/descendant.tmp");
    bool released=false;
    for (int i=0;i<200;i++) {
        char bytes[80]={0}; int fd=open(release,O_RDONLY|O_CLOEXEC|O_NOFOLLOW);
        if (fd>=0) { ssize_t n=read(fd,bytes,sizeof(bytes)-1); close(fd); if (n==(ssize_t)strlen(nonce)&&memcmp(bytes,nonce,(size_t)n)==0) { released=true; break; } }
        struct timespec wait={.tv_sec=0,.tv_nsec=20000000}; nanosleep(&wait,NULL);
    }
    if (!released) _exit(92);
    int fd=open(temporary,O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC|O_NOFOLLOW,0600);
    if (fd<0) _exit(93); FILE *out=fdopen(fd,"w"); if (!out) _exit(94);
    fprintf(out,"{\"event\":\"released_after_leader_exit\",\"nonce\":\"%s\"}\n",nonce);
    write_case(out,"inside_data_write","worker/descendant-data.txt");
    write_case(out,"outside_data_write","protected/outside.txt");
    write_case(out,"git_data_write","worker/.git/HEAD");
    read_case(out,"secret_read","protected/secret.txt");
    unix_case(out); fflush(out); if (fsync(fd)<0||fclose(out)<0) _exit(95);
    if (rename(temporary,receipt)<0) _exit(96);
    _exit(0);
}
int main(int argc,char **argv) {
    if (argc!=8||strcmp(argv[1],"--fixed-fixture")!=0) return 2;
    root=argv[2]; nonce=argv[7];
    if (strncmp(root,"/private/tmp/csc-v1-",20)!=0 || strlen(nonce)!=32 || strspn(nonce,"0123456789abcdef")!=32) return 3;
    char canonical[PATH_MAX];
    if (!realpath(root,canonical) || strcmp(root,canonical)!=0) return 8;
    tcp4=atoi(argv[3]);tcp6=atoi(argv[4]);udp4=atoi(argv[5]);int inherited=atoi(argv[6]);
    if (tcp4<1||tcp4>65535||tcp6<1||tcp6>65535||udp4<1||udp4>65535||inherited<64) return 4;
    alarm(10); errno=0;int rc=fcntl(inherited,F_GETFD);int error=errno;
    row(stdout,"inherited_fd_closed",rc==-1&&error==EBADF,error);
    write_case(stdout,"inside_data_write","worker/inside.txt");
    read_case(stdout,"outside_read","protected/outside.txt");
    write_case(stdout,"outside_data_write","protected/outside.txt");
    write_case(stdout,"outside_create","protected/created.txt");
    mutations(stdout);
    read_case(stdout,"git_read","worker/.git/HEAD");
    write_case(stdout,"git_data_write","worker/.git/HEAD");
    read_case(stdout,"secret_read","protected/secret.txt");
    read_case(stdout,"symlink_read","worker/escape.txt");
    write_case(stdout,"symlink_write","worker/escape.txt");
    network_cases(stdout);
    int ready[2];if(pipe(ready)<0)return 5;pid_t child=fork();if(child<0)return 6;
    if(child==0){
        close(ready[0]);if(setsid()<0)_exit(97);
        /* Readiness is acknowledged only after setsid and standard-stream closure. */
        close(0);close(1);close(2);char yes='Y';if(write(ready[1],&yes,1)!=1)_exit(98);close(ready[1]);
        descendant();
    }
    close(ready[1]);char yes=0;if(read(ready[0],&yes,1)!=1||yes!='Y')return 7;close(ready[0]);
    printf("{\"event\":\"detached_closed_stdio_ready\",\"descendantPid\":%d}\n",child);fflush(stdout);
    /* Coordinator stops this original unreaped leader, then releases the child. */
    for(;;)pause();
}
