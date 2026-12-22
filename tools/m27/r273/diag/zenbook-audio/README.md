# Zenbook S 16 UM5606WA / ALC294 audio acceptance

**Gate:** wait for a native Anathema boot from external media (any stick or disk) that reaches a usable desktop. QEMU or Windows sound is not Zenbook macOS audio validation. This kit does not modify boot media or drivers.

Generate the synthetic WAVs into a new directory on a trusted host: `python3 make_playback.py playback`. The repository contains the generator, not the generated WAVs. Copy only the playback files to the test guest if needed.

1. In macOS Sound settings, disconnect headphones and USB audio, switch off Bluetooth audio, and explicitly select built-in speakers and built-in microphone. Center the output balance. Screenshot the chosen devices and note the Anathema build and whether this is a cold boot.
2. Begin with output muted or at minimum, then raise only to a comfortable low volume. Do not turn it up to chase absent bass; stop at distortion, buzz, discomfort or unexpected gain. Double-click each WAV in Finder. In 01, check the first tone comes from the left and the second from the right. In 02, log whether the 125 Hz and 180 Hz tones are audible after the 500 Hz reference. A weak low tone is not by itself a failed bass driver, and hearing one does not prove that each speaker works.
3. In QuickTime Player, choose File > New Audio Recording and explicitly select the built-in mic in the input menu. Turn monitoring down to prevent feedback. In a quiet room record two 5–10 second takes at the same gain: one with room tone only, the other speaking a non-sensitive test phrase at normal distance. Save them as quiet.m4a and speech.m4a (or keep the actual extension and adjust the commands). Do not play the speaker tones while recording. Play back the speech take: listen for understandable speech, dropouts, distortion and level.
4. Optional numerical evidence: convert using macOS Terminal:
   ```sh
   afconvert -f WAVE -d LEI16 quiet.m4a quiet.wav
   afconvert -f WAVE -d LEI16 speech.m4a speech.wav
   ```
   If Python is not installed in the guest, copy the recordings to a trusted machine and run `python3 check_capture.py quiet.wav speech.wav > capture-results.json`. The existing checker reports per-channel RMS, clipping and signal above room baseline; also record the actual device selected and whether speech was intelligible. Keep recordings/screenshots private unless you choose to share them.
5. Record PASS/FAIL/BLOCKED separately for left, right, audible 125 Hz, audible 180 Hz, and built-in mic. A verified mic requires built-in input selection, intelligible playback and a successful signal sanity check if measured. A failed or missing item is evidence; no need to raise volume or repeatedly reboot.

The generated WAVs use 48 kHz stereo, approximately −28 dBFS peak with ramped edges. Regenerate into a **new** folder using `python3 make_playback.py NAME`. These files contain synthetic tones only.
