## 2027-01-02T02:38:16Z — claude

phase: -
decision: cpal is pinned to the exact version 0.18.2
why: The output pin finds our stream by a name inside cpal; a documented step would not be read during cargo update. Price: cpal fixes need an edit of Cargo.toml
evidence: inferred: the stream name cpal-pulseaudio-<pid> comes from cpal's source and is no public interface
result: keep

