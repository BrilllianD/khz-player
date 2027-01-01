## 2027-01-01T18:07:23Z — claude

User, 2027-01-01: of the minor tasks, 0.9.2 takes only items in code it changes anyway and with a visible effect. From this task: 1, 4, 5. The rest waits until after 0.9.2; do not close the task with the release.

## 2027-01-01T18:22:59Z — claude

Item 1 (composed letters in the search) is dropped from 0.9.2: it needs a normalization crate that is not in Cargo.lock.

## 2027-01-01T19:27:09Z — claude

Items 4 and 5 are done in a3ceb29 (0.9.2, slice 1). Item 1 left the release: it needs a crate that is not in Cargo.lock.

