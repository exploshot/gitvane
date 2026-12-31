job-restoring-discard = Verworfene Änderungen werden wiederhergestellt
job-deleting-discard = Verworfene Änderungen werden gelöscht
restore-discard-failed = Die verworfenen Änderungen konnten nicht wiederhergestellt werden
file-reverted-message = Datei revertiert
discard-cleanup-warning = Alte verworfene Änderungen wurden nicht vollständig aufgeräumt
discard-hunk-message = Hunk verworfen
discard-reset-hard-message = Änderungen verworfen
discard-unknown-operation-message = Änderungen verworfen (unbekannter Vorgang)
discard-unsaved-paths = Diese Pfade wurden nicht gesichert und können nicht zurückgeholt werden
discard-save-required-title = Einige Änderungen können nicht gesichert werden
discard-save-required-warning = Wenn du fortfährst, sind diese Pfade endgültig weg. Gesicherte Änderungen lassen sich in einem Checkout auf demselben Commit zurückholen. Ignorierte Dateien werden nicht gesichert.
discard-without-backup = Ohne Sicherung verwerfen
abort-changes-title = Abbrechen und deine Änderungen verwerfen?
abort-changes-warning = Diese Dateien enthalten Änderungen von Hand. Sie bleiben 14 Tage unter „Verworfene Änderungen“ und lassen sich dort wiederherstellen.
abort-changes-subject = Von Hand geändert
abort-changes-confirm = Abbrechen und aufbewahren
discard-prompt-stale = Dieser Checkout wird nicht mehr angezeigt. Es wurde nichts verworfen. Versuche es von hier aus erneut.
discards-open = Verworfene Änderungen
discards-modal-title = Verworfene Änderungen
discards-loading = Verworfene Änderungen werden gelesen
discards-load-failed = Verworfene Änderungen konnten nicht gelesen werden
discards-empty = Keine verworfenen Änderungen in den letzten 14 Tagen
discards-close = Schließen
discards-column-files = Dateien
discards-column-size = Größe
discards-column-time = Zeit
discards-no-paths = (keine Pfade)
discards-delete-title = Diesen Eintrag endgültig löschen?
discards-delete-warning = Die verworfenen Änderungen dieses Eintrags werden gelöscht und lassen sich nicht zurückholen.
discards-delete-failed = Der Eintrag konnte nicht gelöscht werden
discards-key-hint = Esc schließt
discard-file-warning = Die Änderungen im Arbeitsverzeichnis an dieser Datei werden verworfen. Du kannst sie zurückholen: Verworfene Änderungen werden 14 Tage oder 500 MB pro Repository aufbewahrt, je nachdem, was zuerst erreicht ist. Ignorierte Dateien werden nicht gesichert.
discard-files-warning = Die Änderungen im Arbeitsverzeichnis an diesen Dateien werden verworfen. Du kannst sie zurückholen: Verworfene Änderungen werden 14 Tage oder 500 MB pro Repository aufbewahrt, je nachdem, was zuerst erreicht ist. Ignorierte Dateien werden nicht gesichert.
discard-reset-warning = Der aktuelle Branch wird auf diesen Commit gesetzt, und nicht committete Änderungen werden verworfen. Du kannst sie zurückholen: Verworfene Änderungen werden 14 Tage oder 500 MB pro Repository aufbewahrt, je nachdem, was zuerst erreicht ist. Ignorierte Dateien werden nicht gesichert.
discard-worktree-warning = Lokale Änderungen werden gesichert, bevor das Verzeichnis entfernt wird. Sie können in einem Checkout auf demselben Commit zurückgeholt werden. Ignorierte Dateien werden nicht gesichert.
discard-worktree-branch-warning = Das Worktree-Verzeichnis und sein Branch werden gelöscht. Lokale Änderungen werden vorher gesichert und können in einem Checkout auf demselben Commit zurückgeholt werden. Ignorierte Dateien werden nicht gesichert.
discard-branch-warning = Der Branch und sein Worktree werden entfernt. „Rückgängig“ stellt den Branch wieder her, nicht das Worktree-Verzeichnis. Lokale Änderungen werden vorher gesichert und können in einem Checkout auf demselben Commit zurückgeholt werden. Ignorierte Dateien werden nicht gesichert.
action-restore = Wiederherstellen
discard-files-done = { $count ->
    [one] Änderungen an { $count } Datei verworfen
   *[other] Änderungen an { $count } Dateien verworfen
}
discard-lines-done = { $count ->
    [one] { $count } Zeile verworfen
   *[other] { $count } Zeilen verworfen
}
discard-evicted = { $count ->
    [one] { $count } älterer Eintrag wurde endgültig gelöscht, um Platz zu schaffen.
   *[other] { $count } ältere Einträge wurden endgültig gelöscht, um Platz zu schaffen.
}
discard-not-saved-paths = Zu viele Pfade auf einmal geändert; für diese Änderung wurde nichts gesichert.
discard-not-saved-size = Die Änderung war zu groß zum Sichern; für diese Änderung wurde nichts gesichert.
discard-not-saved-failed = Diese Änderung konnte nicht gesichert werden; es wurde nichts gesichert.
discards-delete = Endgültig löschen
discard-operation-files = Dateien
discard-operation-reset = Hard-Reset
discard-row-first-more = { $first } + { $more } weitere
discards-budget = { $used } von { $max } belegt · { $days } T aufbewahrt
discards-unreadable = { $count ->
    [one] { $count } Eintrag konnte nicht gelesen werden und wurde übersprungen
   *[other] { $count } Einträge konnten nicht gelesen werden und wurden übersprungen
}
discard-restored = { $count ->
    [one] { $count } Datei wiederhergestellt
   *[other] { $count } Dateien wiederhergestellt
}
discard-restored-conflicts = { $restored }, { $conflicts } mit Konflikt übrig
