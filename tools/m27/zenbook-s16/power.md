# Zenbook S16: power boot arguments

For the ASUS Zenbook S16 (UM5606WA). `build-power.sh` builds the two kexts. See also `docs/zenbook-power-plan.md`.

| Argument | Used in the test image | What it does |
|---|---|---|
| `anacpi_events=1` | yes | ACPI events from the firmware instead of polling |
| `anec_query=<ms>` | no | how often the embedded controller is asked for events. On ASUS firmware 100 ms is the default; elsewhere it is off without this. `0` turns it off |
| `anec_trace=1` | no | logs every controller event |
| `anasus_trace=1` | no | logs every ASUS hotkey code |
| `anlid_sleep=0` | yes | closing the lid does not sleep the machine |
| `anacpislack=1` | no | lenient ACPI interpreter |

The file `\anathema\xs3` on the stick offers S3 sleep to macOS. Whether this laptop wakes from it is unknown.
