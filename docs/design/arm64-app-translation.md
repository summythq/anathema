# arm64 app translation: running arm64-only apps on Anathema

Name: Tombolo. What has been measured is in [../tombolo.md](../tombolo.md).

Status: design. Parts of phase 1 exist (`crates/anathema-translate`), nothing of it is in a release. The section "The target: Rosetta in reverse" is from December 25 and 26, 2026, and wins where an older section says otherwise. Its parts that touch the kernel, AnathemaAMFI or m27aot are proposals until destinal has agreed; nobody writes them before that.
Owner of m27aot internals: destinal / netshadow. This design builds on m27aot and its planned Cranelift backend. It does not fork either. destinal has this on their own list too and wants to build it together (hub #872), and their sketch (an oahd-like service, whole-bundle translation, a cache keyed by the binary's hash, retranslation after updates, universal apps untouched) matches this design.

## The goal

A user installs a Mac app on Anathema the normal way (a dmg or zip from the web, later the App Store) and it opens. Today only the ~1008 Apple programs that the installer translates up front run. Any arm64-only app the user adds later fails with "bad CPU type".

Translation happens on the user's own machine, of the user's own copy. Translated output never leaves the machine. This is the same rule destinal set for the system image in hub #780, and it applies here too.

## The target: Rosetta in reverse

aiyan's words: "tombolo should literally be rosetta but just literally in reverse". A person opens an app and it runs. There is no button and no step they have to know about.

It comes in two stages. Stage 1 translates what is a file on the disk, at the latest when it is started. Stage 2 translates what a program makes while it runs.

What stays as it was:

- Gatekeeper judges the original app before anything is translated.
- A translated app never has more rights than the original.
- Translation happens on the person's own PC, of their own copy, and never leaves it.

### Stage 1: every program on the disk

**Which part catches which case**

| Case | Example | Caught by |
|---|---|---|
| App copied to a watched folder | dragged to Applications | the watcher, before the first click |
| App opened before that is done, or from anywhere else | opened straight from the disk image | the catch at start |
| App changed by its own updater | Sparkle | the watcher; the catch at start if the app restarts itself at once |
| Program that arrives later | Vicinae's downloaded Node | the catch at start |
| Command line tool | Homebrew, `~/bin` | the catch at start |
| Library or plug-in a translated app loads later | Python packages, Node's `.node` files | the catch at load |
| Code made while running | V8, Java, .NET | nothing in stage 1, see stage 2 |

The watcher only saves waiting. The catch at start is what makes the feature complete, so it is the part to build first.

**The catch at start.** Today the kernel refuses an arm64-only program with `EBADARCH` ("Bad CPU type in executable"). Instead:

1. The kernel sees that the file has arm64 code and no Intel code, and holds the start.
2. It asks `anathema-translated` for the translation of exactly this file, named by its code hash, not by its path.
3. The daemon answers with one from the cache or makes it. Two starts of the same file wait for the same work.
4. The start begins again from the top, with every check a normal start has.
5. If the daemon says no, doesn't run or doesn't answer, the start fails with `EBADARCH`, as it does today.

The kernel only waits and starts over. It never translates, and it takes no path or file from the program that asked.

There is a way without the kernel: the `execve` and `posix_spawn` functions in our copy of the system libraries could ask the daemon after an `EBADARCH` and try again. It is less work, but a sandboxed program can't reach the daemon, and in a child after `fork` very little is allowed. Recommendation: the kernel. **destinal decides.**

To be measured before either: whether LaunchServices turns an arm64-only app away before anything is started. If it does, opening from Finder needs a change there too, because the kernel never sees the start.

**The catch at load.** A library isn't started, it is loaded with `dlopen`, so the catch at start never sees it. m27aot's runtime can ask the daemon when a translated program's `dlopen` meets an arm64-only file, then load the translation. An app that runs its own Intel half doesn't get this: Rosetta doesn't mix the two either, and such an app looks for Intel plug-ins.

**Where the translation goes.** Phase 1 writes it in place of the original. Rosetta leaves the original alone and keeps the translation in a cache of its own. The second is better for a target like this:

| | In place (built today) | Beside it, in a cache |
|---|---|---|
| Developer's signature | replaced by a local one | stays, and is checked at every start |
| App's own updater, or a program that checks its own files | can refuse, the files have changed | sees what it expects |
| Undo | put the original back | delete the translation |
| Who can change the translation | whoever can change the app | root only |
| Work | done | the kernel and dyld must load the translation for the original, and paths must still name the original |

Recommendation: beside it, with in place as the fallback if dyld can't be made to do it. Whether it can is not proven. **destinal decides**, together with the catch at start, since both sit at the same spot.

**What a person sees**

- *Ready already:* nothing. The app opens.
- *App, not ready:* its icon appears in the Dock as usual. If it takes longer than two seconds, a small window says "Getting <App> ready for this PC", with a bar and "Cancel". It says once "This happens only the first time." Then the app opens by itself.
- *Command line tool or a program started by an app:* it just takes longer. Nothing is printed, because another program may read the output. If it takes longer than ten seconds, a notification says "Getting <name> ready for this PC".
- *The other program gives up waiting:* the translation goes on, so the next try works.
- *Can't be translated, app:* "<App> can't be opened. It is made for Macs with Apple silicon and couldn't be made ready for this PC." Buttons "OK" and "Details"; Details offers the report. If the maker has an Intel version, the message says so and nothing else.
- *Can't be translated, tool:* the same error as today.
- *Failed once:* remembered for this file and this translator version, so the next click answers at once. A new translator tries again.

How long is it? On an M1 with other work running, 10 of the 30 test apps took up to 15 seconds, 18 up to a minute, 26 up to about two minutes. Zed, VSCodium, FreeTube and Blender took 7 to 21 minutes. For those a window with a bar isn't enough: the programs the app needs to start must come first and the rest after it is open. For VSCodium and FreeTube most of the time is one file, so m27aot must get faster on it too.

**Downloaded apps.** Opening one asks what macOS asks today, about the original and before any translation. A refused app isn't translated at all. This replaces the separate question under "Code signing, AMFI and Gatekeeper". With the translation beside the original, the quarantine mark can stay on the original and nothing has to be cleared, which would remove the one place where this design weakens a protection.

**Rights.** AnathemaAMFI no longer allows everything, as the older text below says. It checks Developer ID and App Store signatures, and refuses restricted rights on code that isn't Apple's. A translation signed locally therefore has less than the original: no team, and no rights that need a provisioning profile. That is safe, but some apps lose features. If the original stays and is checked, its verdict could count for its translation, limited to what the original got, and only for a translation the daemon made from exactly that file. That is a change to a security rule, so it needs its own design with destinal, after 0.1.3.

**Size.** Apps came out up to six times as large. That can't ship. The kept original inside the file is the smaller part, and there is next to no padding. It is the translated code:

| File | arm64 code | Translated code | Whole file | Translated file | The same, LZFSE | The same, LZ4 |
|---|---|---|---|---|---|---|
| Account (NetNewsWire, Swift) | 2.1 MB | 11.5 MB | 3.1 MB | 15.6 MB | 4.9 MB | 7.5 MB |
| SpeedCrunch (C++, Qt) | 3.4 MB | 20.6 MB | 7.2 MB | 28.7 MB | 9.9 MB | 14.0 MB |
| QtCore (C++) | 3.8 MB | 21.1 MB | 6.2 MB | 28.1 MB | 9.3 MB | 14.1 MB |

One arm64 instruction becomes about five Intel ones, and about a third of those move values between registers and memory. In order of what they bring:

1. **Compress on disk.** Translated files shrink to about a third with LZFSE. macOS can store files compressed and unpack them as they are read. To be tried: that a compressed program starts, that its signature still checks, and what it costs at start.
2. **Better code** (destinal's): values that stay in registers save space and time at once.
3. **One copy.** In place keeps the whole original app as well, unchanged pictures and all. Beside keeps only translated programs.
4. **Clean up.** A translation goes when its original is gone or has changed. One that wasn't used for 90 days goes too, and is made again when needed.

Proposed limit for the first alpha: the original and its translation together take at most three times the original's programs. The numbers above would just pass with LZFSE (2.4 to 2.6 times) and fail without.

**Done means:** all apps of the table that don't need stage 2 open by a double click on a fresh installation, straight after copying and straight from the disk image. Vicinae's Node is caught and translated. A Homebrew tool runs in Terminal. An app that Gatekeeper refuses leaves nothing in the cache. The size stays under the limit.

### Stage 2: code made while running

aiyan, December 26, 2026: "it should have live and pre translation." Both belong to the product. Tombolo isn't tied to 0.2.0: it ships there only if it is ready, otherwise later. The first alpha has stage 1, once the hang and the size are fixed. Stage 2 follows as soon as it runs something real, with no date promised. The design below is a proposal. Its parts in m27aot and AnathemaAMFI wait for destinal's yes.

**Who needs it.** All programs of the 30 apps were searched for the JIT permission, the system calls for JIT memory and the engines' names. An engine that asks for memory another way would be missed.

| Need | Apps | Without JIT memory |
|---|---|---|
| Can't start | FeedFlow (Java), Stability Matrix (.NET) | Java stops, also with `-Xint`; .NET says "Failed to create CoreCLR" |
| Start only when told | VSCodium, FreeTube, VibeTunnel's server, and the Node that Vicinae downloads (all V8) | V8 stops, unless started with `--jitless` |
| Only a part of the app | Zed (extensions, wasmtime), Blender (one kind of shading), KeePassXC, Clementine and Tauon (text search with PCRE2, which has a slow path) | not tried |
| No sign of it | the other 20, Vicinae's own programs among them | - |

"Without JIT memory" was tried on an M1 with the original programs of FeedFlow, Stability Matrix, VSCodium and VibeTunnel, signed again without the permission. `--jitless` was tried with VSCodium's engine only, without its window. FreeTube and Vicinae's Node use the same engine and weren't tried. m27aot's runtime refuses JIT memory in the same way (`aot_jit_ok` in `rt/aot_abi.c`).

**What it opens up, by kind of app**

| Kind | Needs stage 2 | Why |
|---|---|---|
| Web pages inside an app (`WKWebView`), JavaScriptCore from the system | no | they run in the system's own Intel code. That covers the three Tauri apps and Zen |
| The large browsers | no, where the maker ships an Intel half | the Intel half runs as it is. Of the browsers only Firefox is in the table; others weren't checked |
| Electron apps for arm64 only | yes, for normal speed and WebAssembly | `--jitless` is the way in stage 1 |
| Java and .NET apps for arm64 only | yes, to start at all | no other way was found |
| LuaJIT, PCRE2, wasmtime, a JavaScriptCore of the app's own (Bun) | yes, for that part | LuaJIT and PCRE2 have a slow path without it; the other two weren't tried |
| Emulators | yes | none is in the table except gopher64, where no sign of the usual calls was found |

**What interpreters cost instead.** VSCodium's V8 on the M1, one run, with JIT and with `--jitless`: a counting loop 272 and 950 ms, sorting and text search 49 and 168 ms, JSON 60 and 54 ms. So up to 3.5 times slower, and WebAssembly is gone. Translated code is about three times slower than native by itself, and both add up: a script could take ten times as long as on a Mac. That is an estimate, not a measurement. For stage 1, `--jitless` is still right for V8, because an app that opens slowly is better than one that doesn't. Java and .NET have no such option, so until stage 2 the app should say at once that it can't be used yet.

#### What engines do

Counted on an M3 Pro with the original arm64 engines and a small library that counts their calls. One run each.

| Program | JIT memory | Announcements of new code | Bytes announced | Of those, over older code | Handles signals |
|---|---|---|---|---|---|
| Node 26, prints one line | one block, 256 MB | 29 | 17 KB | 0 | BUS, SEGV |
| Node 26, 3 s of sorting and text | one block, 256 MB | 49 | 28 KB | 2 KB | BUS, SEGV |
| Java, prints one line | one block, 240 MB | 1,139 | 2.4 MB | 2.1 MB | ILL, FPE, BUS, SEGV and more |
| Java, 3 s of lists and maps | one block, 240 MB | 2,409 | 2.6 MB | 2.2 MB | the same |
| .NET (PowerShell), adds two numbers | three blocks, 2.6 GB of addresses | 9,921 | 3.3 MB | 40 KB | ILL, ABRT, FPE, BUS, SEGV and more |
| PCRE2's test program, one pattern | one block, 64 KB | 3 | 2 KB | 0 | none |

What follows from it:

- All four engines announce their new code with `sys_icache_invalidate`. It has to: arm64 may run old code otherwise. x86 needs no such call, so an Intel program's changes would have to be guessed. Here the program tells us.
- Java changes single instructions all the time (1,141 of its 2,409 announcements were 16 bytes or less). Throwing away must be cheap and exact.
- Java and .NET also make memory executable with `mprotect` (3 and 231 times). Watching `MAP_JIT` alone isn't enough.
- Java and .NET use memory faults on purpose, for null checks and to stop their threads. So a fault must show the exact arm64 registers and place.

#### How it works

**1. The app's own code memory is never executable.** When a translated program asks for executable memory, it gets ordinary memory that can be read and written, and the runtime remembers the range as "live". The processor never runs what the app writes there. It is only the input of the translator. All ways to ask end in the same place today and are refused there: `mmap` with `MAP_JIT` or `PROT_EXEC`, `mprotect`, `vm_protect` and the raw system calls. To add: `mach_vm_map` and `mach_vm_remap` with execute permission, and files mapped executable that aren't Mach-O. `pthread_jit_write_protect_np` needs to do nothing.

**2. A loop runs live code piece by piece.** A piece is a run of arm64 instructions up to the next jump. The runtime looks up the piece for the current arm64 address, has it translated if it is new, runs it, and gets the next address back. Pieces that follow each other are linked, so that hot code doesn't go through the loop.

This is a different shape from stage 1, on purpose. Code translated ahead uses one x86 call per arm64 call, so every arm64 frame also has an x86 frame. Engines break that pairing all the time: they throw exceptions by setting `sp` and jumping, replace return addresses, and swap one version of a function for another in the middle. In the loop an arm64 call only sets `x30`, and a return is a jump like any other. There is no x86 frame that could be wrong. One case stays open: an engine that jumps out over a function that was translated ahead. That one has an x86 frame, which must be dropped too, as `longjmp` does today.

**3. Some code from files needs the same shape.** V8 carries 2 MB of ready-made code in its program file (`embedded_blob_code`), called by address and part of the same exceptions. Stage 1 translates it as normal functions. Java's and .NET's own code for this is made at start instead, so it is live anyway. Ranges like V8's should be translated ahead, but in the shape of the loop. The same loop then takes a jump to an address that stage 1 doesn't know, which ends the program today (jump tables in 15 of the 30 apps, and Node, see "What stops V8 before that"). That is the miss handler planned below, and it comes first.

**4. Who translates: the program itself.** The lifter and Cranelift are in a library that the runtime loads at the first request for code memory. Programs without a JIT never load it.

| | In the program | In a helper beside it |
|---|---|---|
| Sandbox | nothing to open: the library is ours, and loaded like any other | needs a new way out of every sandbox |
| Rights | the program already may make code for itself | the helper would write code into other programs |
| Cost per piece | a call | a message there and back |
| Memory | the library's code is shared, its working memory isn't | shared |
| A fault in the translator | ends the app | ends the helper, all apps wait |

Recommendation: in the program.

**5. Calls between the three kinds of code**

| From | To | How |
|---|---|---|
| translated ahead | live | `aot_icall` sees that the target is in a live range and starts the loop. It ends when the code returns to `x30` with the same `sp` |
| live | translated ahead | the loop calls the function, then goes on at `x30` |
| live | system (Intel) | through the same bridges as today. They are chosen by import name when a file is translated; live code has only an address, so the runtime must find name and rule at run time. It does so already for some calls through pointers (`icsig_for`) |
| system (Intel) | live | the system calls an address in memory that isn't executable, and the processor faults there. The runtime's fault handler continues it in the loop. Exact, but far too slow, see below |

The last row was tried in the VM: sorting 1,000 numbers with a live compare function took 53 seconds, about 6 ms a call. The kernel writes "Data/Stack execution not permitted" to its log each time. The test system also sends that to a serial port, so a real PC may be faster, but not fast enough. There is a second trap: programs with their own crash reporter (Electron has one) see faults before our handler does. So functions handed to the system must get a small x86 entry of their own when they are handed over, and the fault stays as the way out for those we didn't see.

**6. Throwing pieces away.** The bridge of `sys_icache_invalidate` drops every piece that overlaps the range, before it returns. The same goes for `ic ivau` in translated code, and for unmapping or remapping the memory. Links into a dropped piece are cut, and its memory is reused only once every thread has been through the loop since. A piece keeps a copy of the arm64 bytes it was made from: a test mode compares them each time and finds an engine that forgot to announce something.

**7. Threads.** One store for all threads, a small table of recent addresses per thread, one lock for making pieces. arm64's memory order needs no extra work, with the fault below as the exception.

**8. Signals.**

- *A signal from outside* (a timer, .NET stopping a thread): our handler notes it, and the loop delivers it at the end of the piece, when all arm64 registers are in place. A linked chain has to notice, so taking a signal cuts the current links.
- *A fault in live code* (null check, stop page): must be delivered at once, with the registers as arm64 would have them at that instruction. Each piece carries a table from its x86 addresses to its arm64 ones, and registers are written back before an instruction that may fault. That costs speed. Doing better needs knowledge from Cranelift about where values are.
- *The handler changes the place to go on:* works, since the loop can start anywhere. Stage 1 can't do this inside a function.

**9. The first seconds.** m27aot translates 0.07 MB (PCRE2) to 0.2 MB (Writer) of arm64 code per second on one core of an M1. PowerShell makes 3 MB while it starts. If all of that ran, it would be 15 to 45 seconds of work at every start, where the original needs half a second on an M3 Pro. So live code needs a translator of its own that is fast first and good second. See "Speed" below; a prototype of it exists.

#### Speed

aiyan: "make the fastest translator on planet earth". So the speed of translating and the speed of the result are both goals. Against Rosetta 2, the only other one we measured, the first is ahead and the second far behind (see "Against Rosetta 2").

**What there is to translate.** The code that PowerShell, Java and Node announce was recorded and sorted by kind of instruction. It stays on aiyan's Mac.

| | Size | What it is |
|---|---|---|
| PowerShell, start | 3.0 MB | 80 % is loading an address, reading a value and jumping: mostly tiny call stubs |
| Java, start | 2.5 MB | 44 % is vector and crypto code, made at every start whether used or not |
| Node, 3 s | 26 KB | reads, writes, constants, jumps |

How much of it really runs isn't known yet.

**Two tiers.**

1. *Fast tier.* One pass, a fixed x86 sequence for each arm64 instruction, no optimizer. Eleven arm64 registers and the vector registers v0 to v7 always sit in the same x86 registers, the others in memory. Each instruction is complete before the next one starts, so the registers are exact at a fault, which also makes the hard part of 8 easier. Only flags and some constants look at the neighbours. It covers whole numbers, floating point and the common vector instructions.
2. *Better tier.* Code that runs often goes to Cranelift in the background, on another core, in larger pieces. The fast version runs until the better one is ready. Not built.

**Translating, the translator alone.** Its first version made 91 to 115 MB/s out of the recorded code in macOS 27.3 (26C62), in a VM on a Core i5-4570 from 2013, one thread. Two things made it dearer since: it now drops flags nobody reads, which makes loops up to twice as fast, and it keeps the state exact at faults. On the M1 that is about 1.3 times the work of the first version. The share of slow instructions, left to Cranelift one by one, fell from 43.9 % to 1.8 % in Java's code with the vector part.

- Baseline, Cranelift on the same input, on the M1 under Rosetta: 0.02 to 0.05 MB/s piece by piece, 0.16 to 0.34 MB/s for whole functions.
- Target: at least 30 MB/s, so that PowerShell's 3 MB take 0.1 s. The translator alone reaches it. In a running program it's 18 to 32 MB/s today, see below. A slow laptop and a whole start of PowerShell weren't measured.

**Is it right?** The judge is a real Apple processor. Test pieces run on the M1 as they are, and translated; all registers, flags and memory must match. The last version: 1,111,480 cases under Rosetta and 255,740 on the Intel PC in macOS, no difference. With faults in the middle: 100,000 and 30,000 cases, different only in registers whose content the processor manual leaves open. The own tests, among them signals, faults, several threads and crash reports, and PCRE2's JIT pass with the fast tier. Not compared: the processor's notes about inexact results and the like (FPSR), except saturation, and a few rare modes (FPCR's DN, AH, FZ16).

#### Against Rosetta 2

Rosetta turns x86 into arm64 on a Mac, Tombolo arm64 into x86 on a PC. They can't be given the same machine code, so the same C, built by the same clang with the same flags for each, is the input. Rosetta ran on an M1, Tombolo in macOS 27.3 in a VM on the Core i5-4570. 27 December 2026.

| Translating while the program runs | Rosetta 2, M1 | Tombolo, i5-4570 |
|---|---|---|
| 3,000 mixed functions, best run | 210 ms | 70 ms |
| the same, median | 218 ms | 119 ms |
| 3,000 functions, whole numbers only, best / median | 167 / 187 ms | 56 / 62 ms |
| 5,000 tiny functions, best / median | 26 / 27 ms | 7.3 / 8.1 ms |
| A new tiny function until its first result, best | 6.7 us | 3.1 us |

| Translating ahead, median | Rosetta 2, M1 | m27aot, 4 cores of the i5-4570 |
|---|---|---|
| 5 MB program | 2.0 s | 19.6 s |
| 20 MB program | 16.7 s | 71.6 s |

| Speed of the result, % of native code on the same machine | Rosetta 2 | Tombolo |
|---|---|---|
| Translated ahead | 79 to 84 % | 50 to 51 % |
| Translated while running | 79 to 81 % | 36 to 37 % |

The last table is the geometric mean of 13 small loops, best runs, with and without vector instructions. A 14th, copying bytes, is left out: clang makes something else of it for each processor.

What isn't even about it:

- Different processors, ours from 2013 and in a VM, Rosetta's from 2020.
- The M1 had other work the whole time (load above 20). That slows Rosetta's half. It was measured twice, hours apart, and the best runs differ by up to 10 %.
- Rosetta spends its time on better code. A program that runs for long gains more from that than from a quick start.
- Small loops, no whole app.

So Tombolo translates running code about 2 to 3.5 times faster, and its result is less than half as good. "Fastest" isn't true as a whole.

**Where the time goes, and what to do next**

1. *Too much x86 code:* about 13 bytes for each arm64 instruction. It costs time to write, and in a running program every new page of it costs a fault: 5,618 in a run of 60 ms. That is the likely reason why it reaches 18 to 32 MB/s there and about 100 alone.
2. *The result of the fast tier* is worst where bytes are copied (3 % of native in the plain version), at sorting (16 %), SHA-256 (19 %) and calls (24 %).
3. *m27aot's calls and floating point:* code that mostly calls reaches 17 to 18 % of native, multiplying matrices 20 to 22 %, sorting floating point numbers 28 to 30 %. The fast tier is ahead of it in most of these. For destinal, as something to look at after 0.1.3.
4. *The better tier,* not built.

**Others.** No published translation speed was found for FEX, Box64 or QEMU, and we haven't measured them. Close relatives, on other input and other PCs: copy-and-patch turns WebAssembly into x86 at about 58 to 78 MB/s, V8's Liftoff at 9 to 16 and Cranelift at about 1 (i7-7700HQ, read off Fig. 17 of [the paper](https://arxiv.org/pdf/2011.13127)). For code quality, published in 2022: 7-Zip under Rosetta 2 reaches 71 % of native, under Box64 57 % on the same Mac ([box86.org](https://box86.org/2022/03/box86-box64-vs-qemu-vs-fex-vs-rosetta2/)). Both translate the other way round and have more registers to work with than the program needs; we have fewer. All code of ours is written from the processor manuals, none from other translators.

**What the prototype can't do:** it never frees its memory and stops when it is full, functions handed to the system still go through a fault (5), and dropping code looks at every piece. It is an experiment on a local branch and isn't meant to be merged.

#### What it needs from the system

| Part | Needs | State |
|---|---|---|
| Kernel | one range that is writable, and the same range executable at another address, or `MAP_JIT` | Chrome's Intel half runs V8 with its JIT on 27.3 (hub #673), so `MAP_JIT` works. Two views work too, tried in the VM. One range that is both is refused without `MAP_JIT` |
| AnathemaAMFI | nothing new expected | to be confirmed in the VM, with a sandboxed and a hardened program |
| Sandbox | nothing: no helper, no new file or service. The library must be readable from inside | to be confirmed |
| m27aot | 16 KB pages, the ranges in `aot_jit_ok`, one test in `aot_icall`, a bridge for the announcement, the signal part, and the lifter as a library | destinal's |

**What touches a protection, and who decides**

| | What changes | Proposed limit | Decision |
|---|---|---|---|
| 1 | Translated programs get code memory, refused to all today | only if the original would get it: its own permissions, read from the original and recorded in the translation. The runtime answers the app; that the kernel enforces the same is part of this decision | aiyan, destinal |
| 2 | A program holds x86 code that nobody signed | the same as every JIT on an Intel Mac. No range is writable and executable at once: made at one address, run at another. The prototype does this in the VM | destinal |
| 3 | On a Mac, a thread that runs JIT code can't write it. Here it can write the arm64 bytes | the bytes aren't executable, and a change counts only once announced. Weaker than Apple silicon, like an Intel Mac | aiyan, destinal |
| 4 | Translated pieces remembered on the disk between starts, only if the two tiers aren't enough | the app hands over arm64 bytes only. The daemon translates and keeps them, per app, writable by root only. No app can put x86 code there | aiyan, destinal, before anybody writes it |

Until these are decided, the strictest version counts: only apps whose original may make code get code memory, and nothing translated while running is kept on the disk.

#### What stops V8 before that

Node 26 was translated whole on the M1 with `main` (922644d8): 111 seconds with 6 jobs, 146 to 349 MB, no part left out. Run there under Rosetta with `--jitless`, it stops twice before its first line. Neither has to do with live code. VibeTunnel's server, also Node, stops at the first one in macOS 27.3, so VSCodium and FreeTube will probably meet it as well.

1. **Pages of 16 KB.** Programs for Apple silicon are built for 16 KB pages, an Intel system has 4 KB ones. V8 asks for memory with just as much room to spare as 16 KB pages need, gets an address that is only aligned to 4 KB, computes a negative rest and gives up ("Check failed: 0 == munmap(address, size)"). With a small test library that answers 16 KB for the page size and aligns new memory to it, Node gets past this point. Proposal: the runtime does the same for translated apps, in `mmap`, `munmap`, `getpagesize`, `sysconf` and the Mach calls. Java and .NET weren't tried. Apple's own programs run as they are and should stay so.
2. **A jump whose target was kept on the stack.** In a function at 0x1005930b4 the address from a jump table is stored and only loaded again right before `br x23` (0x10059334c). m27aot doesn't follow that, and doesn't warn about it either. The program ends with "is not a known function start". This is the case for the miss handler.

Update, 27 December 2026: the experiment gets past both. Programs with live translation see 16 KB pages, system libraries keep 4 KB, and the loop takes the jump. Node then runs simple scripts with `--jitless`, with the same output as on the Mac (on the M1 under Rosetta, not yet in macOS on a PC). What stops it now:

- *An exception caught several calls higher up* ends the program a little later. Probably V8 jumps straight to the handler, and the x86 frames in between stay behind. Not proven, and the next thing to solve, since code from V8's JIT will do the same.
- *Very deep recursion* uses up the 8 MB x86 stack before V8 reaches its own limit.
- *With its JIT* Node crashes at start. The cause isn't known.

#### Order

1. **Merged reads** (stage 1, below). A waiting loop that never ends is worse in programs with many threads, and every JIT engine is one. destinal has it as the first item after 0.1.3 (hub #2648).
2. **Size** (stage 1, above). The first alpha waits for it. Stage 2 adds nothing to the disk, except for remembered pieces.
3. **Pages of 16 KB** (above). Small, and without it Node doesn't start, not even with `--jitless`.
4. **The loop as miss handler,** for code from files. No new permission, and it removes a cause of crashes in stage 1.
5. **Live code, own test programs, then PCRE2:** small pieces, no signals, no exceptions. Both run as an experiment in the VM, with either tier. KeePassXC, Clementine and Tauon use it.
6. **V8:** little code and few signals, but ready-made code in the file, and odd frames. Node first, then an Electron app. `--jitless` stays as the way back.
7. **.NET, then Java:** faults on purpose, much code at start. The fast tier is needed here. These two gain the most, since nothing else helps them, but they are also the hardest.

**Done means,** for each engine: its own tests give the same results as on a Mac, an app of the table that uses it does its main thing, and an app without the permission is still refused.

**The largest risks,** in order: exact faults and signals (8), calls from live code to system functions whose rules aren't known (5), and Java's vector code. The first seconds (9) were the largest until the fast tier was measured. A whole start of .NET has yet to prove it.

#### Memory order

**Does memory order come for free?** Mostly. x86 is the stricter one, so what arm64 code may rely on holds without extra work. That is the opposite of Rosetta, which needs a special mode of Apple's processors for it. Checked in `clif.rs`:

| arm64 | Here | |
|---|---|---|
| Plain reads and writes | plain | free, **with the fault below** |
| Read-acquire, write-release (`ldar`, `stlr`) | atomic read, exchange | right; the write costs more than on arm64 |
| Atomic operations, `cas`, `casp` | locked instructions | right, and stronger than asked |
| `dmb`, `dsb` | full fence, for all kinds | right; those that only order reads (`ishld`) or only writes (`ishst`) need no instruction on x86, only a stop for the compiler |
| Exclusives (`ldxr`, `stxr`) | remember the value, then compare and exchange | not the same: if the value changed and changed back, `stxr` succeeds here and fails on arm64. Code that counts on it could break; none is known |
| System calls | - | no difference found, not studied |

The compiler in between is the exception. Cranelift treats a plain read as private, and drops a second read of the same place when nothing was written in between. arm64 code that waits for another thread this way never sees the change:

```
      ldr  w1, [x2]      ; first look
      cbnz w1, 2f
1:    yield
      ldr  w1, [x2]      ; dropped: the first value is used again
      cbz  w1, 1b        ; never ends
2:
```

Tried on the M1 with `main` (922644d8) and #552: the original ends as soon as the other thread writes, both translations hang. The same with `isb` or nothing in place of `yield`. With `dmb ish` or `ldar` it ends. This is a fault of today's translator, not of stage 2, and it can hit any translated program, Apple's too. How many wait like this isn't known. destinal fixes it, as the first item after 0.1.3. Reads of the program's own memory must not be merged; what that costs has to be measured.

### For destinal, after 0.1.3

1. The catch at start: in the kernel, or in the system library?
2. Translations beside the original, or in place?
3. If beside: may the original's verdict count for its translation, and with which limits?
4. `dlopen` of an arm64-only file from a translated program: may the runtime ask the daemon?
5. Stage 2: the loop as a second shape of translated code, inside the program, with the miss handler as its first step?
6. Stage 2: the four changes under "What touches a protection".
7. 16 KB pages for translated apps: in the runtime, and for all of them?

And for aiyan and rift: the older text has the feature off until a person switches it on. The target says no separate step, so it would be on from the start. That needs a yes from both once the points above are settled.

## What exists today

Read on main at 139364fc. File references are to that commit.

- **m27aot** turns one arm64 Mach-O into one thin x86_64 Mach-O (`tools/m27/aot/src/main.rs`). The exception is a Qt plugin (a `qtmetadata` section): it comes out fat, the translated x86_64 slice plus the input's arm64 slice, because QtCore (built for arm64) checks a plugin's metadata in the slice of its own architecture before it loads it. Fat input is thinned to the arm64 slice (`macho.rs` `thin`). The file type is copied through, so dylibs and bundles go through the same path. There is no special handling or test for them yet.
- **The output keeps every original segment byte-exact** at its original address, adds `__XTEXT`/`__XDATA` with the compiled x86_64 code and patches a `jmp E_<addr>` over every arm function entry (`link.rs:1-4`). So the arm64 code stays in the file as data. Nothing runs it.
- **Imports stay normal dyld imports.** Each one gets a bridge that moves arm64 registers into SysV and calls the x86_64 library (`bridge.rs`, `rt/aot_rt.c`). At runtime a translated program links against the x86_64 shared cache built from the host's Rosetta cryptex (`tools/m27/r273/pipeline/gen_cache.py`) plus on-disk x86_64 dylibs.
- **Unknown code aborts.** An indirect branch to an address inside the image that is not a known function start logs "not a known function start" and aborts (`rt/aot_rt.c:996`). The runtime "translates nothing" (`aot_rt.c:1-3`). There is no interpreter or fallback.
- **No JIT support.** The runtime refuses `MAP_JIT` and executable memory, so that engines take their interpreter if they have one. Faults are report-only (`aot_install_crash`), and exceptions do not cross lifted frames (`aot_cxx.cpp:12`).
- **Signing.** The portable path ad-hoc signs in-process (`codesign.rs`: SHA-256 code directory, entitlements, no CMS). It does not seal bundle resources, which is known issue D2 (`SMAppService` -67056).
- **AMFI on the guest was a stand-in that allowed everything** (no longer true, see "Rights" under stage 1). Every slot returns 0, except the entitlement lookup that reads the program's own XML entitlements (`crates/anathema-xboot/src/boot_data.rs:178`). The csops patch marks every process `CS_SIGNED` (`patches.rs:343`). There is no library validation.
- **Metadata tables are per OS build.** `variadic_db.rs` and `csig_db.rs` come from SDK headers, `swiftpk_db.rs` from framework prologues. A third-party app's own ObjC methods are read from the app itself (`objc.rs`), so they need no table entry. Its calls into SDK functions are covered only as far as those tables are.
- **No cache, no input hash, no version stamp** in the output. The only stamp is `rt.stamp` for the runtime objects (`main.rs:49-56`).
- **m27aot only runs on the build host.** Nothing puts m27aot or clang on the guest (`guest/apply.sh`, `build_root.py`). The installer runs it once per entry of a static list (`tools/m27/r273/pipeline/aot_targets.txt`) and installs the outputs over the original files in place.
- **Translation cost** (destinal, hub #775 and #786): clang is ~95% of translation time. With clang -O2 Finder takes ~119 s and a full system ~8.8 CPU-hours. The Cranelift prototype (`agent/aot-cranelift`, local, behind a cargo feature) took Finder to 13 s and all 1,008 programs to 0.9 CPU-hours, with the same correctness on ssh, kmutil and the NEON tests. Runtime speed is about the same (3.1x native vs 3.0x), worse on FP-heavy code. Clang still builds four small glue files per program, about a week of work to remove. That work is paused, not dropped (hub #829, #872). The owner-approved plan is a full system built and booted with Cranelift, then no clang at all, then FP and vector registers kept in registers.
- **The companion app is our existence proof.** It is arm64 with minos 27, built with Swift 6 and SwiftUI, and it runs through m27aot. It needed fixes for classic lazy binding (#179), NEON `sqdmulh` by element (#180) and a `confirmationDialog` crash, all fixed on main. It also ships a root launchd daemon (`anathema-update-helper`, registered with `SMAppService.daemon`) that watches a request folder. That is the pattern the translation daemon below reuses.

## The biggest scope cut: most apps never need translating

The guest already runs x86_64 code natively, with x86_64 system libraries. Most third-party Mac apps in 2026 still ship universal binaries, or a separate Intel download. For those, the x86_64 slice should run as is, with no translation and with the app's own JIT working natively (V8, LuaJIT and JVMs emit x86_64).

So arm64 app translation only has to cover **arm64-only** Mach-Os. That is a smaller and more predictable set: new SwiftUI apps with a high minimum OS, apps whose developers dropped Intel, and the Apple-silicon download of apps that ship per-arch builds.

This is an assumption to prove first (phase 0). If universal apps hit missing x86_64 symbols (known issue D1 style) or refuse to start for another reason, that is a cheaper bug to fix than any translator work. The companion app should also offer the Intel download of an app when one exists, before it offers translation.

## Design

### When translation happens

| Option | Feels like | Cost | Verdict |
|---|---|---|---|
| At first launch, in the exec path (Rosetta) | Best: open anything, wait once | Needs a kernel hook on `EBADARCH` for arm64 images, plus a UI process the kernel can start | **Stage 1, see above** |
| At install/copy time, from a daemon | Good: apps are usually ready before the first click | FSEvents watcher, no kernel work | **v1** |
| Background sweep only | Poor: "why won't it open?" | Cheapest | No |

v1 is a root launchd daemon, `anathema-translated`, which watches `/Applications`, `~/Applications` and the user's Downloads for new or changed `.app` bundles. It finds every arm64-only Mach-O in a bundle and translates them.

A launch before translation finishes is the case Rosetta handles in the kernel. v1 handles it without kernel work, with a **stand-in executable**. Within a second of seeing a new arm64-only app, the daemon moves the original main executable into the cache and puts a small x86_64 stub of our own in its place. If the user opens the app early, the stub opens a "Getting <App> ready for this Mac" window with progress from the daemon. When translation finishes, the stub `exec`s the real translated program with the original arguments, and the daemon replaces the stub with the real translation. The stub is our code, ~100 KB, and the same for every app (its Info.plist is the app's own, so the Dock icon and name are right).

Command-line tools (Homebrew bottles, `~/bin`) and arm64 plugins that an app downloads at runtime cannot be caught by a folder watcher. They need the exec-path hook (phase 4) or the runtime miss handler (phase 3).

### What gets translated in a bundle

Every Mach-O with an arm64 slice and no x86_64 slice: `Contents/MacOS`, `Frameworks`, `PlugIns` (including app extensions), `XPCServices`, `Library/LoginItems`, `Helpers`, and loose dylibs and bundles anywhere in the bundle. Order: the main executable and the frameworks it links at launch first, since dyld needs all of them to start. Then helpers and XPC services. Then plugins, which can finish in the background.

Fat files with an x86_64 slice are left alone. A fat file with arm64 and arm64e only is thinned to arm64 as m27aot does today.

**The stub window.** While the stub stands in for the main executable, the bundle's signature does not match it. Test that LaunchServices and Gatekeeper don't cache a "damaged" verdict in that window: open the app during translation, then again after.

**Calls between translated images.** destinal/netshadow (hub #872): an app calling a function exported by its own translated framework goes through the same import bridge as a call into the system, so it works today but pays the bridge cost on every call. Bundles with frameworks and plugins should be translated as one set, so their imports resolve to translated images. A cross-image fast path (bind the import straight to the other image's lifted function) is a phase 2 item, and only if measurement shows the bridge cost matters next to the callee's own work. destinal's conditions (review on PR #195):

- Both images come from a compatible m27aot, checked from the stamp at bind time, else the normal bridge is used.
- The fast entry is published somewhere dyld can bind it (a second exported name per function, or a table section the runtime patches at load), since dyld binds to the normal export.
- It keeps everything the bridge does beyond moving registers: the CEXC exception checks after calls, `this` in x0 for C++ (#172), and the va_list and sret hints (#177).

### Where translations live, and invalidation

Translations are written **in place**, as the installer does for Apple's programs. In place means dyld, LaunchServices, Spotlight and `NSBundle` need no changes.

The original arm64 file is kept, keyed by content, in a root-owned cache that never leaves the machine:

```
/Library/Anathema/Translation/
  originals/<sha256 of the arm64 slice>      original file, for retranslation and "undo"
  manifest.sqlite                            path, bundle id, version, input sha256, output sha256,
                                             m27aot version, rt.stamp, OS build, status, time taken
  logs/<bundle id>/<date>.log                translation log, kept 7 days
```

Each output also carries a small `__ANATHEMA,__xlate` section, so a file can be checked without the database. Today m27aot writes no stamp at all. destinal agreed to add it in m27aot (phase 1, review on PR #195), with these rules:

- It holds a format version, the input hash, the m27aot version and backend (C/clang or Cranelift, per unit or "mixed"), the rt stamp, the OS build, and a hash of the metadata tables (`variadic_db`, `csig_db`, `swiftpk_db`). A table fix repairs crashes in apps already translated, so it has to trigger retranslation even when the OS build didn't change.
- It is deterministic: no timestamps, no host paths. It is off by default, behind a flag, because the installer compares its builds byte for byte across Linux and Windows (`--deterministic`, compare-direct). The daemon passes the flag and the installer can adopt it once it is stable.
- It is written before signing, so it is inside the hashed range of the code directory.

A file needs (re)translating when any of these change:

1. It is arm64-only (new install, or an app update such as Sparkle replaced the bundle).
2. Its stamp's m27aot version or rt stamp is older than the installed translator (a translator update, shipped by Anathema like every other update).
3. Its stamp's OS build or metadata-table hash differs from the installed ones (an Anathema OS update changes the x86_64 cache, and a translator update can change only the tables).

Case 2 and 3 retranslate from `originals/`, in the background, oldest-used first. App updates (case 1) are just new files. The daemon can tell an update from a fresh install by bundle id and drop the old originals.

Disk cost: measured on 30 apps, a translated app is up to six times the original, plus the kept original. See "Size" under stage 1. The companion app shows this per app with an "undo translation" button that puts the original back.

### Code signing, AMFI and Gatekeeper

AMFI will run the output: the stand-in allows everything and the entitlement lookup reads the program's own entitlements. m27aot keeps the signing identifier but drops entitlements unless `--entitlements` is passed, so the daemon reads them from the original (`m27aot --dump-ents`) and passes them back in (found with Maccy, which would otherwise lose its sandbox). The real problems are elsewhere:

1. **Trust before rewriting.** Rewriting removes the developer's signature, so the daemon must decide whether to trust the app first. Before translating a quarantined app, it verifies the original's signature and notarization ticket with the guest's own Security framework (code signature checks are just hashes and certificates, so the CPU type doesn't matter) and records the verdict and team ID in the manifest. A stapled ticket is checked offline. An unstapled one needs the network: with no network the app stays untranslated, says it is waiting for a connection, and offers "Open anyway". Unsigned or failing apps get the same choice macOS gives today ("Open anyway" in the companion app), never a silent translation. In v1 the user is also asked once per app after a passed check ("<App> was checked: signed by <team>, notarized. Get it ready for this Mac?").
2. **Gatekeeper after rewriting.** An ad-hoc signed app with a quarantine flag will be refused at launch. After a passed check, the daemon clears `com.apple.quarantine` on the translated bundle. This is the one place where the design deliberately weakens a protection, so it is gated on step 1 and logged. It is a relaxed security check under AGENTS.md hard line 5, so the commit that adds it and PROGRESS.md must say so.
3. **Bundle seal (known issue D2).** m27aot does not seal `Contents/_CodeSignature/CodeResources`. Apps with login items or helpers registered through `SMAppService` fail with -67056, exactly as the companion did. Sealing the bundle "as `codesign -s -` does" is already the known fix and is a phase 1 prerequisite. m27aot works one file at a time and a seal can only be made after every Mach-O in the bundle is final, so it is a separate step (`m27aot seal-bundle <app>`, or the daemon). It signs nested code inside-out (frameworks, helpers, XPC services, login items, plugins, then the main executable) and then writes `CodeResources` with the nested code's hashes, in `codesign --deep` order. destinal is taking it.
4. **Team ID.** Ad-hoc signatures have no team ID. Keychain access groups, app groups and some XPC peer checks use it. Copying the original team ID into the ad-hoc signature would fix that, but it states something untrue about who signed the file and would make our signatures look like the developer's to anything that trusts team IDs. destinal leans against it, and the design does not do it. Before calling these features broken, test which ones actually fail without a team ID under Anathema's AMFI stand-in: keychain access groups may still work from the entitlements. Any change of this default is an owner decision for aiyan and rift.

### JIT apps

| JIT | Where it runs on Anathema | What v1 does |
|---|---|---|
| JavaScriptCore inside `WKWebView` | In the system's x86_64 WebKit | Works natively, nothing to do |
| V8 in a universal or Intel Electron app | x86_64 slice | Works natively, nothing to do |
| V8 in an arm64-only Electron app | Writes arm64 at runtime | Launch with `--js-flags=--jitless` (V8's no-JIT mode, used on iOS). Slower JS, no WebAssembly. Phase 2 |
| LuaJIT, JVM, .NET, emulators in arm64-only apps | Write arm64 at runtime | Not supported in v1. See stage 2 above |

To make JIT apps fail cleanly instead of strangely, the runtime should answer `mmap(MAP_JIT)` with `EPERM` and log one line naming the app. Most JIT engines fall back to an interpreter when they cannot get executable memory. That is a small runtime change in phase 2.

### What the user sees

In the companion app, a "Translated apps" list: name, icon, state (translating with progress, ready, failed, not needed because the app has an Intel slice), size on disk, time taken, and buttons for "translate again" and "undo". A notification when a newly installed app is ready. The progress window from the stand-in stub for early launches. A failed translation or a runtime abort (`aot_die`) produces a local report the user can choose to send, using the companion's existing report flow (opt-in, no tracking, as for everything else in it).

The UI says "getting <App> ready for this Mac", never "translating arm64 to x86_64". Technical detail goes in the log.

### Getting it into the companion app

**Off by default.** The companion gets a "Translated apps" screen with one switch, "Get newer Mac apps ready for this Mac", and one paragraph under it: apps made only for Apple silicon are rebuilt on this PC, the original is kept, the developer's signature is replaced by a local one, and nothing leaves the machine. The image ships `anathema-translated` and `m27aot` with a launchd job that stays idle until the switch is on. This is the second setting in the app, next to the update check (`docs/companion-app.md` needs that line changed).

**Talking to the daemon.** Same pattern as the update helper, no XPC. The app drops a request file into `/Library/Anathema/Translation/requests/` (`{"action":"enable"}`, `disable`, `undo` or `retry` with an app path), written under a dot name and renamed. The daemon trusts nothing in it: the file's owner must be an administrator, and an app path must be one the daemon already has in its manifest or finds in a watched folder. The daemon answers by writing `status.json`, readable by everyone, and the existing read-only socket stays for the stub.

**Progress.** `status.json` lists each app with a name, a state (`waiting`, `working`, `ready`, `failed`, `undone`), files done and total, and bytes used. The screen polls it every half second while anything is working. A working row reads "Getting <App> ready for this Mac" with a determinate bar (files done of total, from the queue the daemon already builds). A finished one says "Ready" and offers "Undo". A failed one says "<App> could not be made ready. It was left as it was." with "Try again" and the report button. Turning the switch off stops new work. It does not undo apps already done.

**Where it stands.** `anathema-translated --install` installs in place with an atomic exchange and `--undo` restores the original. The daemon also reseals the bundles it changed (`seal.rs`), in the clone before the exchange. A bundle whose main program has an Intel slice keeps its developer's signature and is not resealed. Not built yet: the request and status files, the switch, the screen, and the trust check for downloaded apps (until then they are left untouched, so most apps from a browser are not translated).

## AOT, JIT or hybrid

| | AOT (m27aot) | Dynamic translator (Rosetta's JIT half, FEX-style) |
|---|---|---|
| Code it sees | Everything the lifter can find statically | Everything that actually runs, including JIT output and self-modifying code |
| Startup | Instant after the one-time cost | Slow first run of every block, unless cached |
| Steady speed | ~3x native today, whole-program optimised | Usually worse: small blocks, less optimisation |
| Work for us | Exists, ~1008 programs proven | New: block cache, code invalidation, signals, threads, self-modifying detection |
| Unknown indirect targets | Abort today | Natural |

Recommendation: **hybrid, built in this order.**

1. **AOT for everything on disk** (phases 1 and 2). This is m27aot as it is, made to run on the guest, and it covers SwiftUI and AppKit apps, frameworks and plugins in bundles.
2. **A runtime miss handler in the same process** (phase 3). When `aot_icall` hits an arm64 address that is not a known function start, or a `MAP_JIT` region is entered, lift the code from there with the same lifter and compile it with Cranelift's JIT module (`cranelift-jit`), then patch the call site. (Stage 2 above replaces the details: live code runs in a loop, not as patched calls.) The original arm64 bytes are already in the file (`link.rs` keeps every segment byte-exact), so the lifter has its input. This turns today's abort into a slow path. It reuses netshadow's Cranelift backend instead of a second translator, and it makes the Cranelift work pay twice.
3. **JIT engines** (phase 3, after the miss handler). See stage 2 above; the program's own announcements replace the page protection planned here before. This is where most of the risk is. It only matters for arm64-only apps that ship their own JIT and have no interpreter fallback.

A separate dynamic translator written from scratch (or adopting FEX or Box64, which go x86 to arm64, the wrong direction) is not recommended. It would duplicate the lifter and the bridges, and the bridges (ObjC variadics, Swift packed args, by-value structs) are where most of m27aot's hard-won correctness lives.

## The translator on the guest

The daemon needs a translator that runs on Anathema itself. m27aot is our own Rust and Cranelift is pure Rust, so a native `x86_64-apple-darwin` build should run without translation. Nobody has built it for that target yet (hub #872), so phase 1a proves it. destinal decided (review on PR #195) that the Cranelift work resumes right after beta1 in the planned order: a full system built and booted with it, then the clang-free glue, then FP and vector registers kept in registers. The two back ends:

- **Clang path (works today, development fallback only):** ship an x86_64 macOS clang with m27aot, plus the prebuilt rt objects and the `sdkfree` headers (m27aot's `--portable --sdkfree` mode already needs only clang and those). Clang is ~95% of the time: about two minutes for a Finder-sized app on a laptop, and roughly 400 MB of disk for clang and its headers. We would build that clang ourselves (an LLVM build for x86_64-apple-darwin, our own artifact, not Apple's).
- **Cranelift path (preferred):** once the four glue files are generated directly (destinal's ~1 week estimate, paused), m27aot needs no C compiler at all. About 10x faster, a few MB on disk, and one translator for the installer, the guest and the phase 3 miss handler.

Recommendation: v1 runs on Cranelift and ships no clang to the guest. The daemon calls m27aot the same way either way, so development can start on the clang path before the glue lands.

### Interface between the daemon and m27aot

A command line, not a library: a translator crash or memory spike stays out of the daemon, and it can run unprivileged. One run per Mach-O:

```
m27aot <input> -o <output> --backend cranelift --work <dir> --jobs N
```

- The input is the daemon's own copy of the original. The output is a temporary path the daemon renames. m27aot writes nothing outside `-o` and `--work`, and parallel runs are safe. The prebuilt rt objects ship beside the binary (`--rt-objs`).
- Signing is ad-hoc with no team ID, and keeps the input's identifier and entitlements. Until m27aot does that by default, the daemon passes `--entitlements` from `--dump-ents`.
- Exit status 0 means the output is complete.

Asked of destinal and netshadow (hub, answering #998), not agreed yet: entitlements carried by default (already on their list, hub #910), `--ident` for translation, exit codes 2 (input not supported), 3 (translation failed) and 4 (out of memory or disk), a JSON `--report <file>`, and progress lines on stderr.

## Three test apps

All three are arm64-only builds we get or make ourselves, so the tests prove translation and not the x86_64 slice. None of them is redistributed: each is downloaded or built on the test machine.

1. **SwiftUI: Maccy 2** (open source, MIT clipboard manager). Built from source with `ARCHS=arm64` and a high minimum OS, so it is guaranteed arm64-only. It covers SwiftUI and SwiftData, a menu bar item, pasteboard, a login item through `SMAppService` (which tests the D2 bundle-seal fix) and the Accessibility permission prompt (TCC). Needs: phase 1 only. It is close to the companion app, so it should be the first to work.
2. **Electron: Visual Studio Code, the Apple-silicon download** (an arm64-only zip; its Intel download is the control for phase 0). It covers a huge `Electron Framework` (translation time and memory on a laptop), many helper apps (GPU, renderer, plugin), XPC and Chromium's sandbox, V8's JIT, and `node` native modules loaded with `dlopen` from inside the bundle. Needs: phase 1 for the bundle, phase 2 for `--jitless` and the `MAP_JIT` refusal, and the cross-image fast path for acceptable speed.
3. **Plugins and JIT: Blender, the Apple-silicon download.** It covers Python and its C extension modules loaded at runtime, add-ons and pip wheels installed later into `~/Library/Application Support` (arm64 code the folder watcher never sees), and OSL's LLVM JIT for CPU shading. Needs: phase 1 for the bundle, phase 3 for add-ons installed later and for OSL. GPU rendering is out of scope here, and the test runs with CPU-only rendering. This is the stretch target.

Our own companion app stays the regression test for every phase.

## Phases

| Phase | What | Ships after |
|---|---|---|
| 0 | Prove the cut: universal and Intel-only apps run unmodified on the 26C62 guest | beta1 |
| 1 (stage 1) | Translator on the guest, `anathema-translated` daemon, in-place translation with the stand-in stub, manifest and cache, bundle seal, trust check, companion list | **v1** |
| 2 | Cross-image fast path, `MAP_JIT` refusal and `--jitless` for Electron, retranslation on translator and OS updates, biggest-first scheduling | v1.1 |
| 3 | Runtime miss handler with Cranelift JIT, then JIT engines | later |
| 4 | Exec-path hook for `EBADARCH` (CLI tools, apps run from anywhere): **now part of stage 1**. App Store | stage 1, App Store later |

### v1 scope cut

v1 is phases 0 and 1: **an arm64-only app dragged into Applications gets translated in the background and opens.** Universal apps are not touched. If the app opens before translation finishes, it shows a progress window and then opens.

Out of v1, and called out as scope creep if it comes up:

- **Mac App Store.** It needs a working Apple ID sign-in on non-Apple hardware, which is tied to the post-beta SMBIOS opt-in. Native Mac App Store apps are, as far as we know, not FairPlay-encrypted (iOS apps are), so once the store works they go through the same daemon.
- **iOS and iPadOS apps on Mac.** FairPlay-encrypted and tied to Apple hardware. Never.
- **Apps with their own JIT and no interpreter fallback**, and arm64 code that apps download at runtime. Phase 3.
- **CLI tools and Homebrew.** Phase 4.
- **Third-party kexts and system extensions** (DriverKit dexts). Separate design.
- **Performance work** (FP and vector registers in memory, hub #786). That is m27aot's own roadmap, owned by destinal/netshadow.

## Risks

1. **Unknown indirect targets abort** (`aot_rt.c:996`), and third-party compilers produce patterns Apple's programs don't (A10's jump tables were found with a test program). Until phase 3 these are hard crashes. Mitigation: run the three test apps and a wider set of popular arm64 apps early, and file each new pattern in KNOWN-ISSUES.md.
2. **Metadata tables have gaps.** The variadic, csig and swiftpk tables were generated against what Apple's own programs need. Third-party apps call SDK functions in other ways, and each gap is a B-class crash. Mitigation: check that the generators cover the whole public SDK, not just the functions the 1008 programs import.
3. **Translation time and memory on users' machines.** Electron Framework is far larger than Finder. With clang this could take tens of minutes and several GB of RAM. Mitigation: Cranelift, translate the launch set first, cap jobs by RAM as the installer does.
4. **Trust.** Clearing quarantine and re-signing is a real weakening of Gatekeeper, done by a root daemon. A bug here is a security bug. Mitigation: only after a passed signature and notarization check, logged, and reviewed as security-sensitive code.
5. **Team ID and keychain features** break for re-signed apps. Owner decision, see above.
6. **Updaters.** Sparkle and similar updaters verify the new version against the old app's signature. The old app is now ad-hoc signed, so some updaters may refuse to update. Mitigation: the trust check records the original team ID, and the daemon can answer for the original. To test with a Sparkle app in phase 1.
7. **Legal.** Translation stays on the user's machine, of the user's copy, like the system image. No shared translation cache, ever, without an owner decision.
8. **m27aot ownership.** Several pieces (the stamp section, bundle sealing, the cross-image fast path, the miss handler) are changes inside m27aot. They go through destinal/netshadow as PRs or requests, and are never done next to their work. destinal accepted this and offered to do the stamp, the seal step and the `MAP_JIT` refusal in phases 1 and 2.

## Builder prompts

Each prompt is self-contained and ready to paste into a fresh builder session. Each says what done means. None of them changes m27aot without destinal/netshadow agreeing first: those steps say so.

### Phase 0: prove universal and Intel apps run

> Anathema boots macOS 27.3 (26C62) on x86_64 PCs. Its system libraries are x86_64, from the x86_64 shared cache built in `tools/m27/r273/pipeline/gen_cache.py`. Goal: show whether third-party apps with an x86_64 slice run unmodified on the guest. On a 26C62 guest booted from main (QEMU is fine, see `tools/m27/r273/README.md`), install and open: Visual Studio Code (Intel download), Firefox (universal), VLC (universal), Rectangle (universal), one Sparkle-updated app, one app that uses Metal (the Metal device is hidden from UI processes for now, so note whether it falls back or fails) and one that uses a network extension or the sandbox. Copy them in with the guest's own tools, do not modify them. For each, record: opens yes or no, crash reports (`~/Library/Logs/DiagnosticReports`), missing-symbol errors from dyld, and whether the JIT works (VS Code: open the developer tools console). Also record what LaunchServices says when you open an arm64-only app (the VS Code Apple-silicon download). Write the results to `docs/design/arm64-app-translation-phase0.md` and open a PR. Do not change any code. Do not commit any app binaries.

### Phase 1a: m27aot on the guest (with destinal/netshadow)

> Read `docs/design/arm64-app-translation.md`. Goal: m27aot runs on the Anathema guest itself and translates one arm64-only app. destinal scheduled the Cranelift backend and its clang-free glue for right after beta1: use it if it has landed (check hub #builds). Only if it has not, and development cannot wait, build an x86_64-apple-darwin clang from LLVM 23.1.5 (our own build, same version the installer bundles) and use `m27aot --portable --sdkfree` as a development fallback that is not shipped. Build m27aot for `x86_64-apple-darwin`. Ship m27aot, the rt objects and (if needed) clang under `/Library/Anathema/Translation/bin` through the normal image build (`build_root.py`), never as Apple binaries. Done when, on a 26C62 guest, `m27aot` translates the Maccy 2 executable (built from source with `ARCHS=arm64` on a Mac) and its frameworks, and Maccy opens. Record translation time and peak memory. PR into main, test on QEMU.

### Phase 1b: m27aot stamp and bundle seal (destinal/netshadow's call)

> Read `docs/design/arm64-app-translation.md` and `tools/m27/aot/KNOWN-ISSUES.md` (D2). destinal/netshadow own m27aot and offered to do both of these, so ask in hub #builds first. (1) Behind a flag, write a deterministic `__ANATHEMA,__xlate` section before signing, with the fields listed under "Where translations live". Add `m27aot --stamp <file>` that prints it. (2) Add a separate seal step (`m27aot seal-bundle <app>`) that signs nested code inside-out and then writes `CodeResources`, so `SMAppService.register` stops returning -67056. Test: the companion app's `SMAppService.daemon` registration and Maccy's login item both succeed on a 26C62 guest. Existing m27aot tests must pass unchanged.

### Phase 1c: the translation daemon and stub

> Read `docs/design/arm64-app-translation.md`, sections "When translation happens", "What gets translated" and "Where translations live". Build `anathema-translated` in Rust as a root launchd daemon, plus the stand-in stub (x86_64, Swift or Rust, under 200 KB). The daemon watches `/Applications`, `/Users/*/Applications` and `/Users/*/Downloads` with FSEvents, finds arm64-only Mach-Os in new or changed `.app` bundles, swaps in the stub for the main executable within a second, moves originals to `/Library/Anathema/Translation/originals/<sha256>`, translates the launch set first and the rest after, records everything in `manifest.sqlite`, and replaces the stub when done. The stub talks to the daemon over a Unix socket, shows a native progress window ("Getting <App> ready for this Mac"), and `exec`s the translation with the original argv when ready. Before translating a quarantined app, verify the original's signature and notarization with the Security framework, record the result and team ID, and clear quarantine only after a pass. Unsigned or failing apps wait for the user. Retranslate when the stamp's m27aot version, rt stamp or OS build differs. Done: dragging Maccy 2 (arm64-only) into Applications on a 26C62 guest makes it open, both when opened right away (progress window) and after waiting. Undo restores the original byte for byte. Unit tests for the scanner and the manifest. PR into main.

### Phase 1d: companion app list

> Read `docs/design/arm64-app-translation.md`, section "What the user sees", and `docs/companion-app.md`. Add a "Translated apps" screen to the companion app that reads the daemon's manifest over its socket: icon, name, state with progress, size on disk, time taken, "translate again" and "undo". Post a notification when a new app is ready. Use the companion's existing report flow for failures (opt-in only). Words for users only, nothing like "arm64" or "x86_64" on screen. Follow Apple's HIG and the companion's existing style. Done when the screen works against the phase 1c daemon on a 26C62 guest, with screenshots in the PR.

### Phase 2: Electron and JIT refusal

> Read `docs/design/arm64-app-translation.md`, sections "JIT apps" and "Three test apps". With destinal/netshadow's agreement (ask in hub #builds), add to the m27aot runtime: `mmap` with `MAP_JIT` and `mprotect` adding `PROT_EXEC` to anonymous memory return `EPERM`, with one log line naming the program. Add a cross-image fast path so a translated image calling an export of another translated image binds straight to its lifted function. In `anathema-translated`, detect Electron apps (an `Electron Framework.framework`) and launch them with `--js-flags=--jitless`. Done when the arm64-only VS Code opens a folder, edits a file and runs its integrated terminal on a 26C62 guest, with startup time recorded against the Intel download.

### Phase 3: runtime miss handler (design first, destinal/netshadow lead)

> Read `docs/design/arm64-app-translation.md`, section "AOT, JIT or hybrid". Write a design (not code) for an in-process miss handler: when `aot_icall` reaches an arm64 address that is not a known function start, or code in a writable and executable region runs, lift it with m27aot's lifter and compile it with `cranelift-jit`, then patch the call site. Cover thread safety, write-invalidation of JIT pages, signals inside JIT code, and how much of m27aot's lifter must be linked into every translated program. This is destinal/netshadow's area: write it with them, in `docs/design/aot-miss-handler.md`.

## Credits and sources

The m27aot facts, measurements and the Cranelift prototype numbers are destinal and netshadow's (hub #775, #786, #829, and KNOWN-ISSUES.md from #170). The no-redistribution rule for translated output is theirs (hub #780).
