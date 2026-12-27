# Background analysis job for whole tracks

Decodes whole files through src/job.rs, cancellable; results in the database (schema v9) by path and file stamp. The ReplayGain scan of 0.10.0 uses it too.
- Done when: a result survives a restart, a changed file is analysed again, and playback does not stutter meanwhile.
