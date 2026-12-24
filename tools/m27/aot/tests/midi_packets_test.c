// MIDIPacketList in translated code: arm64 starts each packet of a list at a 4-byte boundary (MIDIPacketNext rounds
// up), x86_64 right after the previous one's data. Builds lists with MIDIPacketListAdd and walks them, then sends them
// through CoreMIDI (MIDISend to a virtual destination, MIDIReceived from a virtual source) to read procs and blocks.
#include <CoreMIDI/CoreMIDI.h>
#include <dispatch/dispatch.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static const Byte ev[][3] = {{0x90, 0x3c, 0x40}, {0xc0, 0x05}, {0xf8}, {0x80, 0x3c, 0x00}, {0xb0, 0x07}};
static const int evlen[] = {3, 2, 1, 3, 2};
#define NEV 5

static int build(MIDIPacketList *pl, size_t size, int same_time) {
  MIDIPacket *p = MIDIPacketListInit(pl);
  for (int i = 0; i < NEV; i++) {
    p = MIDIPacketListAdd(pl, size, p, same_time ? 1000 : 1000 + i, evlen[i], ev[i]);
    if (!p) return i;
  }
  return NEV;
}

// the packets' bytes, in order, and the packet count
static int flatten(const MIDIPacketList *pl, Byte *out, int *npk) {
  int n = 0;
  const MIDIPacket *p = &pl->packet[0];
  for (UInt32 i = 0; i < pl->numPackets; i++) {
    memcpy(out + n, p->data, p->length);
    n += p->length;
    p = MIDIPacketNext(p);
  }
  *npk = (int)pl->numPackets;
  return n;
}

static Byte want[16];
static int nwant;

// count: print the packet count (events at one time may share a packet, as CoreMIDI decides)
static void show(const char *what, const MIDIPacketList *pl, int count) {
  Byte b[512];
  int npk = 0, n = flatten(pl, b, &npk);
  int ok = n == nwant && !memcmp(b, want, n);
  if (count) printf("%s: %d packets, %d bytes, %s\n", what, npk, n, ok ? "same bytes" : "WRONG bytes");
  else printf("%s: %d bytes, %s\n", what, n, ok ? "same bytes" : "WRONG bytes");
}

// what a read proc or block got, across however many calls CoreMIDI makes
typedef struct {
  Byte b[512];
  int n;
  dispatch_semaphore_t done;
} sink;

static void take(sink *s, const MIDIPacketList *pl) {
  int npk = 0;
  Byte b[512];
  int n = flatten(pl, b, &npk);
  if (s->n + n <= (int)sizeof s->b) memcpy(s->b + s->n, b, n);
  s->n += n;
  if (s->n >= nwant) dispatch_semaphore_signal(s->done);
}

static void readproc(const MIDIPacketList *pl, void *refcon, void *src) {
  (void)src;
  take(refcon, pl);
}

static void result(const char *what, sink *s) {
  long timedout = dispatch_semaphore_wait(s->done, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC));
  if (timedout && !s->n) printf("%s: nothing arrived\n", what);
  else if (timedout) printf("%s: only %d bytes arrived, %s so far\n", what, s->n, !memcmp(s->b, want, s->n < nwant ? s->n : nwant) ? "same bytes" : "WRONG bytes");
  else printf("%s: %d bytes, %s\n", what, s->n, s->n == nwant && !memcmp(s->b, want, nwant) ? "same bytes" : "WRONG bytes");
}

// The system's MIDI server ends 5.5 s after its last client. A client made just then gets an error, in a native program too, and
// so does every further one of that process: start again as a new process.
static MIDIClientRef client_of_this_process(char **argv) {
  MIDIClientRef client = 0;
  const char *e = getenv("MIDI_TEST_TRY");
  int try = e ? atoi(e) : 0;
  if (!MIDIClientCreate(CFSTR("m27aot midi test"), NULL, NULL, &client)) return client;
  if (try == 10) return 0;
  char n[12];
  snprintf(n, sizeof n, "%d", try + 1);
  setenv("MIDI_TEST_TRY", n, 1);
  usleep(1000000);
  execv(argv[0], argv);
  return 0;
}

int main(int argc, char **argv) {
  MIDIClientRef client = client_of_this_process(argv);
  for (int i = 0; i < NEV; i++) {
    memcpy(want + nwant, ev[i], evlen[i]);
    nwant += evlen[i];
  }
  // a guard after the list: MIDIPacketListAdd must not write past listSize
  struct {
    Byte list[1024];
    Byte guard[16];
  } buf;
  memset(buf.guard, 0xa5, sizeof buf.guard);
  MIDIPacketList *pl = (MIDIPacketList *)buf.list;
  printf("MIDIPacketListAdd added %d of %d\n", build(pl, sizeof buf.list, 0), NEV);
  show("list of distinct times", pl, 1);
  printf("MIDIPacketListAdd added %d of %d\n", build(pl, sizeof buf.list, 1), NEV);
  show("list of one time", pl, 0);
  // room for exactly the first three, arm spaced: 4 + (13 -> 16) + (12 -> 12) + 11
  printf("small list: %d added\n", build(pl, 4 + 16 + 12 + 11, 0));
  int guard = 1;
  for (int i = 0; i < 16; i++) guard &= buf.guard[i] == 0xa5;
  printf("guard %s\n", guard ? "ok" : "OVERWRITTEN");

  build(pl, sizeof buf.list, 0);
  if (!client) {
    printf("no MIDI server\n");
    return 0;
  }
  // MIDISend to a virtual destination with a read proc, then one with a block
  sink s1 = {.done = dispatch_semaphore_create(0)}, s2 = {.done = dispatch_semaphore_create(0)};
  sink *ps2 = &s2; /* a block captures the pointer, not a copy */
  MIDIEndpointRef d1, d2;
  MIDIPortRef out;
  MIDIDestinationCreate(client, CFSTR("m27aot dest proc"), readproc, &s1, &d1);
  MIDIDestinationCreateWithBlock(client, CFSTR("m27aot dest block"), &d2, ^(const MIDIPacketList *l, void *src) {
    (void)src;
    take(ps2, l);
  });
  MIDIOutputPortCreate(client, CFSTR("out"), &out);
  // timestamp 0: now
  MIDIPacket *p = &pl->packet[0];
  for (UInt32 i = 0; i < pl->numPackets; i++, p = MIDIPacketNext(p)) p->timeStamp = 0;
  MIDISend(out, d1, pl);
  result("MIDISend to a read proc", &s1);
  MIDISend(out, d2, pl);
  result("MIDISend to a read block", &s2);

  // MIDIReceived from a virtual source to input ports with a proc and with a block
  sink s3 = {.done = dispatch_semaphore_create(0)}, s4 = {.done = dispatch_semaphore_create(0)};
  sink *ps4 = &s4;
  MIDIEndpointRef src;
  MIDIPortRef in1, in2;
  MIDISourceCreate(client, CFSTR("m27aot source"), &src);
  MIDIInputPortCreate(client, CFSTR("in proc"), readproc, &s3, &in1);
  MIDIInputPortCreateWithBlock(client, CFSTR("in block"), &in2, ^(const MIDIPacketList *l, void *c) {
    (void)c;
    take(ps4, l);
  });
  MIDIPortConnectSource(in1, src, NULL);
  MIDIPortConnectSource(in2, src, NULL);
  MIDIReceived(src, pl);
  result("MIDIReceived to a read proc", &s3);
  result("MIDIReceived to a read block", &s4);
  return 0;
}
