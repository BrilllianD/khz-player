## 2027-01-02T02:12:09Z — claude

slice 8 of 0.9.2

## 2027-01-02T02:55:31Z — claude

Fixed in fa6d58c (review fixes 15bc090). Every panel switch in a window narrower than 560 points keeps its width, height still grows when needed. Such a width is never saved: a restart, double size or a scale change uses the saved width. Checked in the headless box: 400 points after Alt+E at scales 0.75, 1 and 2.

