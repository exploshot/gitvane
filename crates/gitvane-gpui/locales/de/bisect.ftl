bisect-history-menu-action = Ursache suchen…
bisect-commit-menu-action = Dieser Commit ist fehlerhaft, Ursache suchen
palette-action-bisect = Bisect: den Commit finden, der etwas kaputt gemacht hat
bisect-preview-title = Den Commit finden, der das kaputt gemacht hat
bisect-good-label = Gut (hat funktioniert)
bisect-bad-label = Schlecht (kaputt)
bisect-good-placeholder = Ein Commit, Branch oder Tag, der noch funktioniert hat
bisect-bad-placeholder = Ein Commit, Branch oder Tag, der kaputt ist
bisect-swap = Tauschen
bisect-first-parent-only = Nur den ersten Parents folgen
bisect-paths-label = Auf Pfade begrenzen (optional)
bisect-paths-placeholder = Ein Pfad pro Zeile
bisect-start = Starten
bisect-cancel = Abbrechen
bisect-preview-loading = Der Commit-Bereich wird geprüft…
bisect-preview-needs-pair = Wähle einen guten und einen schlechten Commit, um fortzufahren.
bisect-preview-merge-base-note = Der gute und der schlechte Commit liegen nicht auf derselben Linie. Der Bisect beginnt bei ihrer Merge-Base.
bisect-preview-cleanup-note = Build-Ausgaben in diesem Ordner werden beim Stoppen gelöscht.
bisect-bar-testing = Bisect läuft
bisect-bar-needs-good = Markiere den aktuellen Commit als gut oder schlecht, um fortzufahren.
bisect-bar-needs-bad = Markiere den aktuellen Commit als gut oder schlecht, um fortzufahren.
bisect-bar-off-commit = Der Bisect-Worktree steht nicht auf dem Commit, der getestet werden soll.
bisect-bar-leftover = Dieser Bisect ist fertig, wurde aber nicht gestoppt.
bisect-bar-without-checkout = Dieser Bisect hat keinen Worktree, in dem getestet werden kann.
bisect-bar-unreadable = Der Zustand dieses Bisects konnte nicht gelesen werden.
bisect-bar-fixed-since = Der schlechte Commit ist jetzt vom guten Commit aus erreichbar. Wähle das Paar erneut.
bisect-good = Gut
bisect-bad = Schlecht
bisect-skip = Überspringen
bisect-take-back = Letzte Antwort zurücknehmen
bisect-next = Zum Commit für den Test wechseln
bisect-open = Öffnen
bisect-view-result = Ergebnis ansehen
bisect-stop = Stoppen
job-bisect-start = Bisect wird gestartet
job-bisect-step = Antwort wird gespeichert
job-bisect-stop = Bisect wird gestoppt
job-bisect-run = Automatischer Bisect läuft
bisect-result-title = Erster fehlerhafter Commit
bisect-result-ambiguous-title = Mehrere Commits könnten der erste sein
bisect-result-ambiguous-line = Git konnte das nicht auf einen einzigen Commit eingrenzen. Wähle unten einen aus, um damit zu arbeiten.
bisect-result-pull-request-not-found = Für diesen Commit wurde kein Pull Request gefunden
bisect-result-pull-request-not-connected = Verbinde ein Konto, um seinen Pull Request nachzuschlagen
bisect-result-pull-request-failed = Der Anbieter konnte nicht gefragt werden
bisect-result-pull-request-unsupported = Dieser Anbieter kann den Pull Request zu einem Commit nicht nachschlagen
bisect-result-tested-title = Getestete Commits
bisect-result-revert = Revertieren
bisect-result-open = Öffnen
bisect-result-copy-report = Bericht kopieren
bisect-result-stop = Stoppen und aufräumen
bisect-result-close = Schließen
bisect-stop-confirm-title = Diesen Bisect stoppen?
bisect-stop-confirm-warning = Beim Stoppen wird der Ordner dieses Worktrees gelöscht, einschließlich ignorierter Dateien wie Build-Ausgaben.
bisect-stop-confirm-warning-other = Dieser Bisect wurde woanders gestartet. Beim Stoppen endet nur der Test, sein Worktree bleibt erhalten.
bisect-stop-confirm = Stoppen
bisect-stop-dirty-title = Dieser Worktree hat ungespeicherte Änderungen
bisect-stop-dirty-warning = Beim Stoppen wird der Worktree gelöscht. Eine Kopie dieser Dateien bleibt unter „Verworfene Änderungen“ erhalten. Ignorierte Dateien wie Build-Ausgaben bleiben nicht erhalten.
bisect-stop-dirty-confirm = Trotzdem stoppen
bisect-stopped = Bisect gestoppt
bisect-stopped-worktree-removed = Bisect gestoppt und sein Worktree entfernt
bisect-start-failed = Der Bisect konnte nicht gestartet werden
bisect-step-failed = Diese Antwort konnte nicht gespeichert werden
bisect-stop-failed = Der Bisect konnte nicht gestoppt werden
bisect-preview-failed = Der Commit-Bereich konnte nicht geprüft werden
bisect-mark-possible = Noch zu testen
bisect-possible-failed = Die Commits, die noch zu testen sind, konnten nicht markiert werden.
bisect-mark-current = Wird gerade getestet
bisect-mark-good = Als gut markiert
bisect-mark-bad = Als schlecht markiert
bisect-mark-skipped = Übersprungen
worktree-remove-bisect = In diesem Worktree läuft ein Bisect. Stoppe ihn zuerst
bisect-automatic = Automatisch…
bisect-run-title = Für jeden getesteten Commit einen Befehl ausführen
bisect-run-command-label = Befehl
bisect-run-command-placeholder = Wird jedes Mal neu eingegeben, nie gespeichert
bisect-run-location-host = Auf diesem Computer, mit deinen Rechten
bisect-run-resolving = Es wird geprüft, wo das laufen kann…
bisect-run-not-allowed-title = Nicht erlaubt
bisect-run-not-allowed-remote = Automatisches Bisect funktioniert nur bei einem Repository, das auf diesem Computer geöffnet ist.
bisect-run-confirm = Bestätigen
bisect-run-run = Ausführen
bisect-run-stop = Stoppen
bisect-run-stopping = Wird gestoppt…
bisect-run-stopped = Gestoppt
bisect-run-interrupted = Der automatische Bisect-Lauf wurde unterbrochen, als GitVane geschlossen wurde. Der Bisect bleibt, wo er ist. Führe den Befehl erneut aus, um fortzufahren.
bisect-run-back = Zurück
bisect-run-access-scope = Das wird für das Repository gespeichert und gilt auch für Agent-Runs.
bisect-run-gone = Dieser Bisect ist nicht mehr verfügbar.
bisect-run-paused-title = Diesen Commit bestätigen
bisect-run-cancelled = Automatischer Lauf abgebrochen. Die bisher gespeicherten Antworten bleiben erhalten.
bisect-run-start-failed = Der automatische Bisect konnte nicht ausgeführt werden
bisect-run-access-failed = Es konnte nicht geprüft werden, wo das laufen kann
bisect-run-guest-unavailable = so, wie das Repository Befehle ausführt, geht es gerade nicht
bisect-run-view-closed = die Ansicht des Repositories wurde währenddessen geschlossen
bisect-preview-first-commit = Erster Commit zum Testen: {$short_oid}
bisect-preview-worktree = Läuft in einem eigenen Worktree: {$path}
bisect-stop-dirty-subject = {$modified} geänderte und {$untracked} nicht versionierte Pfade
bisect-run-testing-line = { $short_oid } wird getestet
bisect-run-stopped-line = Gestoppt: {$reason}. Es wurden keine weiteren Commits markiert.
bisect-preview-commits = { $count ->
    [one] { $count } Commit zu testen
   *[other] { $count } Commits zu testen
}
bisect-preview-steps = { $count ->
    [one] Etwa { $count } Schritt
   *[other] Etwa { $count } Schritte
}
bisect-last-step = Letzter Schritt
bisect-steps-left = { $count ->
    [one] Noch etwa { $count } Schritt
   *[other] Noch etwa { $count } Schritte
}
bisect-bar-more-running = { $count ->
    [one] { $count } weiterer Bisect läuft
   *[other] { $count } weitere Bisects laufen
}
bisect-revert-to-branch = { $oid } revertieren? Der neue Commit kommt auf { $branch }.
bisect-revert-to-head = { $oid } revertieren? Der neue Commit kommt auf den losgelösten HEAD.
bisect-run-timeout = Zeitlimit je Lauf in Sekunden (1 bis { $maximum })
bisect-run-tested-line = Getestet: { $commit }
bisect-run-steps-left-line = Verbleibende Schritte: { $steps }
bisect-report-first-bad = Erster fehlerhafter Commit: { $commit }
bisect-report-tested = Getestete Commits:
