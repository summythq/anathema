# AnathemaEM: Intel I210 / I211 / I350 / 82576 gigabit Ethernet

An `IOEthernetController` for the copper I210 (8086:1533, 1534, 1535, flashless 157b), the I211 (8086:1539), the
I350 (8086:1521) and the 82576 (8086:10c9, quad copper 10e8 and 1526, 82576NS 150a), ported from OpenBSD's em(4),
which drives them as `em_i210`, `em_i350` and `em_82576`.

- `em/`: OpenBSD's em shared code (`sys/dev/pci/if_em_hw.c/h`, `if_em_osdep.h`, `if_em_soc.h`; BSD-3-Clause Intel,
  ISC), each file with its header and `$OpenBSD$` revision. Changes are marked in the files: local includes,
  `if_em_osdep.h` loses OpenBSD's `pci_attach_args` and sleeps in `msec_delay`, and `if_em.h` is cut down to the
  tunables and macros used, plus the OpenBSD kernel glue in macOS terms (MMIO for bus_space, IODelay for DELAY) and a
  minimal `em_softc` with the members the shared code reads.
- `AnathemaEM.cpp`: the IOKit side, after OpenBSD's `if_em.c` 1.389 (BSD-3-Clause, its header kept): attach, hardware
  init, Tx/Rx unit setup, MSI-X queue mapping, interrupts, link, filters, media. The IOKit structure follows
  AnathemaIGC. Where the parts differ it follows if_em.c: packet buffer 34K (I210) or 32K (I350, 82576), CRC
  stripping asked for on the I210/I350 and done in rxeof on the 82576, TARC0's speed-mode bit at 1000 Mbit/s on the
  82576; the I350's EEPROM sections per LAN function and its 82580-family PHY are the shared code's.
- What it does: one Tx and one Rx queue; MSI-X with one vector for the queue pair and link events (MSI, then the
  legacy line, if MSI-X cannot be had); advanced Tx data descriptors and legacy Rx descriptors, as OpenBSD uses them;
  frames copied through 2 KB DMA buffers; IPv4/TCP/UDP checksum offload both ways; 10/100/1000 media with
  autonegotiation, 10/100 forced. Status (RS) is asked for on every 32nd frame and whenever the ring runs low.
  NVM: the I210's flash (checksum checked) or the I211's iNVM, through the shared code.
- Left out: RSS and more queues, TSO, jumbo frames, VLAN tag offload, smart speed, fibre/SerDes/SGMII parts (only
  copper IDs are matched, and a port whose link mode is not copper is refused), Wake on LAN, sleep/wake, the I350's
  SR-IOV. EEE is as the shared code sets it for the I210 and I350 (on).
- IONetworkingFamily on 27 leaves the BSD input counters at 0; received frames are added there with
  `ifnet_stat_increment_in`.

Built by the stick with `M27_NET_EM=1` (needs `M27_NET=1`). Tested only in QEMU, no real card yet: the I210/I211
(Anthem's `nic=i210`), the I350 (`nic=i210` with `qemu_args="-global i210.device-id=0x1521"`) and the 82576 (QEMU's
own `-device igb`: `nic=i210 network=none qemu_args="-netdev user,id=n0 -device igb,netdev=n0"`). The other 82576
IDs (10e8, 1526, 150a) and the I210's 1534/1535 are matched but were never run. The third-party AppleIGB (`M27_NET_3P`) matches the same IDs: do not build both.
