# QA bridge (NGG-3646)

Development-only. Build with `--features qa-bridge` in a debug profile; release builds fail to compile and the release lanes enable only `runtime-shaders`.

Socket: `<app data dir>/qa-bridge/bridge.sock` (directory 0700, socket 0600, path logged at startup). One JSON request per line, one JSON reply per line, max 4096 bytes per request.

```
{"command":"state"}
{"command":"screenshot","path":"/abs/path.png"}
{"command":"act","action":"select_tab","index":0}
{"command":"act","action":"open_page","page":"dashboard|pull_requests|workspace|agents|settings"}
{"command":"act","action":"click","element_id":"<debug selector from element_ids.rs>"}
{"command":"act","action":"type_text","text":"..."}
{"command":"act","action":"press_key","key":"cmd-k"}
```

Replies: `{"ok":true,"result":...}` or `{"ok":false,"error":{"error":"<kind>"}}`. Screenshots shell out to macOS `screencapture -R` over the window bounds (GPUI cannot render offscreen outside tests), so the window must be visible and unobscured.
