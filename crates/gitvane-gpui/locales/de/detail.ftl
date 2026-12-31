detail-title = Commit-Details
detail-idle = Wähle einen Commit, um seine Details zu sehen
detail-load-failed = Die Commit-Details konnten nicht geladen werden
detail-commit-missing = Commit nicht verfügbar
detail-commit-missing-line = Dieser Commit ist nicht mehr im geladenen Verlauf. Wähle einen anderen Commit.
detail-outside-window = Commit außerhalb des geladenen Verlaufs
detail-outside-window-line = Dieser Commit ist älter als der geladene Teil des Graphen. Lade mehr Verlauf, um ihn zu öffnen.
detail-path-missing = Einer geänderten Datei fehlt der Pfad
detail-no-files = Dieser Commit hat keine geänderten Dateien
detail-commit-label = Commit
detail-parent-label = Parent
detail-root-parent = Root-Commit
detail-root-diff = Erster Commit: Alle Dateien sind gegenüber einem leeren Baum neu.
detail-selected-guidance = Sobald der Verlauf indiziert ist, erscheint er, falls er erreichbar ist. Du kannst auch einen anderen Commit wählen.
hash-previous = Vorheriger Commit
hash-merged = Gemergter Commit
hash-previous-hint = Der vorherige Commit auf dem Branch, in den gemergt wurde. Der Diff unten vergleicht mit diesem Commit.
hash-merged-hint = Der letzte Commit des Verlaufs, der mit diesem Merge dazukam.
hash-merge-explanation = Dieser Merge führt mehrere Verläufe zusammen. Der Diff unten vergleicht mit „Vorheriger Commit“.
hash-reveal = Commit im Verlauf zeigen
detail-file-not-in-diff = Die ausgewählte Datei ist nicht im geladenen Diff
job-loading-detail = Commit-Details werden geladen
detail-files-eyebrow = GEÄNDERTE DATEIEN
detail-history = Verlauf
detail-blame = Blame
detail-view-tree = Baum
detail-view-list = Liste
detail-stats-failed = Die Zeilenzahlen konnten nicht geladen werden
inspection-failed = Verlauf oder Blame der Datei konnte nicht geladen werden
inspection-no-history = Diese Datei hat keinen Verlauf
inspection-no-lines = Diese Datei hat keine Zeilen
blame-line-number-overflow = Eine Zeilennummer im Blame liegt außerhalb des unterstützten Bereichs
blame-lines-out-of-order = Die Zeilen im Blame sind nicht in der richtigen Reihenfolge nummeriert
blame-this-commit = Dieser Commit
blame-before-history = Älter als der Verlauf hier
blame-show-commit = Commit zeigen
blame-needs-target = Für Blame brauchst du eine ausgewählte Datei an einem bekannten Commit
blame-before-change = Blame vor dieser Änderung
job-loading-file-history = Verlauf der Datei wird geladen
job-loading-blame = Blame der Datei wird geladen
job-loading-stats = Zeilenzahlen werden geladen
stats-binary = bin
stats-pending-reason = Geänderte Zeilen werden im Hintergrund gezählt
stats-unavailable-provider = Der Anbieter hat für diese Datei keine Zeilenzahlen gemeldet
detail-committed = committet {$when}
detail-files = {$count ->
    [one] {$count} Datei geändert
   *[other] {$count} Dateien geändert
}
stats-truncated = Zeilenzahlen für {$shown} von {$total} Dateien
detail-copy-full-hash = Vollständigen Commit-Hash kopieren
blame-needs-repository = Blame braucht einen lokalen Klon dieses Repositorys
relative-seconds = { $count ->
    [one] vor 1 Sekunde
   *[other] vor { $count } Sekunden
}
relative-minutes = { $count ->
    [one] vor 1 Minute
   *[other] vor { $count } Minuten
}
relative-hours = { $count ->
    [one] vor 1 Stunde
   *[other] vor { $count } Stunden
}
relative-days = { $count ->
    [one] gestern
   *[other] vor { $count } Tagen
}
