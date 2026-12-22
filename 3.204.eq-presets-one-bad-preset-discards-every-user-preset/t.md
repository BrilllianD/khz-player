# EQ presets: one bad preset discards every user preset

Loading the user preset file is all or nothing: one invalid entry drops every user preset
(AY9).

- Where: `src/eq_presets.rs:103`
- Done when: a file with one bad and two good presets loads the two good ones and reports the
  bad one by name.
