## 2026-12-31T02:54:55Z — claude

The user relaxed C6 on 2026-12-31: lead 0.2 s for MP3 and AAC; AAC exact except the noise bands of PNS. The slice stays in 0.9.1.

## 2026-12-31T03:50:39Z — claude

Slice 5 task 2 of 0.9.1.

## 2026-12-31T04:00:07Z — claude

Task 2 done in f9ca72c, pushed: exact frames after a seek in MP3, AAC and Opus in Ogg and MP4. Found on the way: Opus in MP4 lost its first 13.5 ms (pre-skip read with the wrong byte order), fixed too. A target less than one lead past the end now seeks and gives no frames; the engine never asks for one. Next: task 3, WebM and MKV.

