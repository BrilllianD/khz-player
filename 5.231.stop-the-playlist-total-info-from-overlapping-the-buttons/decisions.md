## 2026-12-26T02:21:15Z — Bronnikov Aleksandr

phase: -
decision: Footer drops the download label, then the selection, then elides the totals; full text in a tooltip; draws nothing when not even an ellipsis fits
why: Default D3 of the outline; the menus stay usable and Downloads stays reachable through ADD
evidence: inferred: the info label is laid out with Extend in a right-to-left layout, so it grows left over the menus
result: open

## 2026-12-26T02:28:17Z — Bronnikov Aleksandr

phase: -
decision: While the footer has no room for the DL label, there is no footer click to Downloads; ADD > Downloads… stays the way in
why: Alternative: keep a click target in the shortened footer; a click on the totals does nothing today, and the menu already opens the list
evidence: inferred: src/ui/playlist_panel.rs footer paints the DL label only when footer_fit returns dl
result: open

