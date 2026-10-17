/* Built only for this disposable differential. The fixture is selected at
 * compile time; no caller-supplied executable or PID is accepted at runtime. */
#include <stdio.h>
#ifndef CODESWITCH_FD_CONTROL_FIXTURE
#error "Set CODESWITCH_FD_CONTROL_FIXTURE to the exact compiled absolute fixture path"
#endif
int codeswitch_fd_control_probe_parent(const char *, int);
int main(void) {
    static const int modes[] = {0, 2};
    int failed = 0;
    for (unsigned i = 0; i < sizeof(modes) / sizeof(modes[0]); i++) {
        int result = codeswitch_fd_control_probe_parent(CODESWITCH_FD_CONTROL_FIXTURE, modes[i]);
        printf("control=pure-fd mode=%d fixedStage=%d\n", modes[i], result);
        failed |= result != 0;
    }
    return failed;
}
