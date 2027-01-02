## 2027-01-02T07:22:20Z — claude

0.9.2 slice 14

## 2027-01-02T08:37:26Z — claude

Done in 4b19eab. Cause: the server answers set-default-sink before the session manager has changed the default, so the test opened too early; it waits now, 60 of 60 loaded runs, 13 of 60 failed without the wait. The same gap in kHz is closed: a default that differs from the opened sink at the first look reopens once. Not run live with the player itself.

