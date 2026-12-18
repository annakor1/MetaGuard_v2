#!/bin/bash
# Запуск MetaGuard с полными логами (Rust stderr + состояние сессии)
# Логи Rust: /tmp/opencode/mg-rust.log
# Панель debug в UI: внизу слева (Ctrl+Shift+D сворачивает/разворачивает кнопку)
LOG=/tmp/opencode/mg-rust.log
: > "$LOG"
echo "=== MetaGuard debug launch $(date) ===" >> "$LOG"
exec /home/Technik12345/codex-4/MetaGuard/src-tauri/target/release/metaguard >> "$LOG" 2>&1
