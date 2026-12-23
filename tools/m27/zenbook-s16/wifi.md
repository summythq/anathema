# Zenbook S16: Wi-Fi build and boot arguments

For the ASUS Zenbook S16 (UM5606WA, MediaTek MT7925). `build-wifi.sh` fetches the firmware (pinned, checked by SHA-256) and
builds `AnxWiFi80211.kext`. For a stick, `M27_WIFI=native M27_WIFI_MT76=1` does the same in step 70.

| Argument | Used in the test image | What it does |
|---|---|---|
| `anxwifi_country=US` | yes | the country, two letters. Use your own; without it the strictest rules apply |

Do not put a Wi-Fi password in the boot arguments. `anathema-wifi save` keeps it in a file only root can read.
