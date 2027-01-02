## 2027-01-02T06:36:12Z — claude

0.9.2 slice 13

## 2027-01-02T07:22:13Z — claude

713dd6f: a gain change while a track plays is reached over 10 ms; the key check (3d71623) compares unchanged gain and joins bit for bit. Known limits: two parts of one recording with different track gains keep the step at their join in Track mode; a change in the last 10 ms before a join, or just where a chained file changes its rate, is still one step.

