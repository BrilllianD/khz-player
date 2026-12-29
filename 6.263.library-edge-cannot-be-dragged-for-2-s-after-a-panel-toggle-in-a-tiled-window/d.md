## 2026-12-29T21:03:04Z — Bronnikov Aleksandr

Fixed in b993845, tests in 1430445. The library's edge follows the mouse right after a panel switch; it is pinned only while the window settles after a start or a zoom change. Limit: a drag that ends inside the 2 s wait saves only the library's width.

