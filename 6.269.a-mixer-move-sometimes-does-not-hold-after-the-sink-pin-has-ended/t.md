# A mixer move sometimes does not hold after the sink pin has ended

Under full CPU load the live test `named_output_stays` (`src/audio/sink_pin.rs`) failed 1 of 10 runs at "after mixer move to C": `pactl move-sink-input` succeeded, but the stream stayed on A. Seen at 083fa2e and at 0724631, never in idle runs.

Proven: the pin's thread had ended 3.7 s earlier in the logged run, and nothing else in kHz moves streams.
Not proven: that the sound server alone is at fault. The pin's earlier move leaves the stream target A in the server, and no run without a pin reached this step. A race with the default change about 1 s before the move is possible too.

Deciding check, in the private PipeWire session of slice 16 (never the user's own session), under load, many runs:
1. No pin and no move to A: stream on A, one default change, then a move to C.
2. The same with one `pactl` move to A while B is the default, which copies the pin's move.
Failures in the first arm clear the pin; failures only in the second point at the pinned target.
