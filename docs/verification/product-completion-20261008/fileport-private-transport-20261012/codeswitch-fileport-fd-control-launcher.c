#include <stdio.h>
int codeswitch_fileport_probe_parent(const char *, int);
int main(void) {
    int failed = 0;
    for (int mode = 0; mode < 3; mode++) {
        int result = codeswitch_fileport_probe_parent("/private/tmp/codeswitch-fileport-fixture-fd-control", mode);
        printf("mode=%d fixedStage=%d\n", mode, result);
        failed |= result != 0;
    }
    return failed;
}
