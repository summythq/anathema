// the spin lock cursor.cpp uses, for cursorcheck.cpp
#pragma once
struct IOSimpleLock;
typedef bool IOInterruptState;
IOSimpleLock *IOSimpleLockAlloc();
void IOSimpleLockFree(IOSimpleLock *l);
IOInterruptState IOSimpleLockLockDisableInterrupt(IOSimpleLock *l);
void IOSimpleLockUnlockEnableInterrupt(IOSimpleLock *l, IOInterruptState s);
