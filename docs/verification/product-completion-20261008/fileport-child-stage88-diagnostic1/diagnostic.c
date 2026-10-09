#include <stdio.h>
int codeswitch_fileport_probe_parent(const char *, int);
int main(int argc, char **argv) {
 if (argc != 2) return 2;
 int failed = 0;
 for (int mode=0; mode<3; mode++) { int result=codeswitch_fileport_probe_parent(argv[1],mode); printf("%d %d\n",mode,result); fflush(stdout); if(result!=0)failed=1; }
 return failed;
}
