# Spectrum freezes while a video track plays

Found in the 0.4.0 manual walkthrough (2026-12-17). While a video track plays in the mpv window, the spectrum/scope on the main window freezes on its last frame. With video on, the audio is played by libmpv, not by the khz-player engine, so the visualizer gets no samples and nothing resets it.

Expected (designer to pick, smallest first): when the current track plays through mpv, the visualizer decays to flat / shows an idle state, as it does on pause or stop, instead of a frozen frame. Feeding real samples from mpv (e.g. an af lavfi/astats tap) is a larger option, after 0.4.0 if wanted. Test: on a switch to a video track the spectrum state is cleared.
