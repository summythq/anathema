#include "../_types.h"
#ifndef SDKFREE_SYS_RESOURCE_H
#define SDKFREE_SYS_RESOURCE_H
#ifdef __cplusplus
extern "C" {
#endif
#define PRIO_PROCESS 0
int setpriority(int, id_t, int);
#ifdef __cplusplus
}
#endif
#endif
