agent-changes-open = Änderungen öffnen
agent-changes-none = Keine Dateien geändert.
agent-changes-not-committed = Nicht committet
agent-changes-commits-pending = Commits sind lesbar, sobald der Durchlauf endet.
agent-changes-partial = Die Liste ist gekürzt, die Summen sind unvollständig.
agent-changes-commits-cut = Nicht jeder Commit ist aufgelistet.
agent-changes-not-started = Für diesen Run gibt es keine Arbeitskopie mit Änderungen.
agent-changes-worktree-gone = Die Kopie des Runs existiert nicht mehr.
agent-changes-worktree-changed = Die Kopie des Runs wurde von etwas anderem geändert.
agent-changes-start-unknown = Es ist nicht bekannt, wo der Run begonnen hat.
agent-changes-not-read = Die Änderungen konnten nicht rechtzeitig gelesen werden.
agent-changes-read-again = Erneut lesen
agent-changes-cannot-open = Diese Änderungen lassen sich nicht öffnen.
agent-changes-started-from = Ausgangspunkt
agent-output-latest = Letzte Ausgabe
agent-output-none-yet = Noch keine Ausgabe.
agent-changes-load-failed = Die geänderten Dateien des Runs konnten nicht gelesen werden
agent-output-load-failed = Die letzte Ausgabe des Runs konnte nicht gelesen werden
agent-activity-commit = {$short_id} {$subject} committet
agent-changes-totals = { $count ->
    [one] { $count } Datei, +{ $added } −{ $removed }
   *[other] { $count } Dateien, +{ $added } −{ $removed }
}
agent-changes-more = { $count ->
    [one] { $count } weitere Datei hier nicht aufgeführt
   *[other] { $count } weitere Dateien hier nicht aufgeführt
}
