## 2026-12-31T00:15:53Z — Bronnikov Aleksandr

phase: -
decision: While Downloads is open the failure messages and their Details buttons are drawn in egui Order::Tooltip, above the modal
why: The modal's backdrop takes the click; Order::Foreground would compete with the modal after each press inside it
evidence: inferred: egui 0.36.2 compare_order sorts by Order first; test key_check_details_under_a_dialog_or_menu pins the closing
result: open

