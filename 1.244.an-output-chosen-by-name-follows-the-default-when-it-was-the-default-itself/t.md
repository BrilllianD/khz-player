# An output chosen by name follows the default when it was the default itself

Found in hand-check walkthrough 222, block C (main 5f77b23, PipeWire 1.6.12, WirePlumber 0.5.19).

Steps: choose the headset by name in Settings while it is also the system default; change the default to the speakers.
Expected: playback stays on the headset.
Actual: the stream moves to the speakers, and back with the default.

Not done by the player: it does not reopen the output, and `pacat --device=<headset>` moves the same way, with `pactl set-default-sink` and `wpctl set-default` alike. Likely cause: the WirePlumber setting `linking.follow-default-target` (default true: "Streams connected to the default device follow when default changes"); not proven by turning it off. A named output that is not the default stays put (speakers pinned, default changed from the headset to HDMI and back).

- Done when: the stream of a named output stays, or the limit is written in the README.
