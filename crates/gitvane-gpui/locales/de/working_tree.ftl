working-title = Arbeitsbereich
job-loading-working = Arbeitsbereich wird geladen
job-loading-worktree-status = Status des Worktrees wird geladen
worktree-state-mismatch = Der gelesene Stand des Worktrees passt nicht zur Anfrage
worktree-status-failed = Der Status eines Worktrees konnte nicht geladen werden
job-loading-working-diff = Diff des Arbeitsbereichs wird geladen
job-opening-working-file = Datei im Arbeitsbereich wird geöffnet
working-diff-subject = Arbeitsbereich
group-staged = Gestaged
group-unstaged = Nicht gestaged
group-untracked = Nicht versioniert
action-stage-lines = Ausgewählte Zeilen stagen
action-unstage-lines = Ausgewählte Zeilen unstagen
action-discard-lines = Ausgewählte Zeilen verwerfen
action-stage-all = Alle stagen
action-unstage-all = Alle unstagen
action-stage-filtered = Gefilterte stagen
action-unstage-filtered = Gefilterte unstagen
working-filter-placeholder = Dateien filtern
job-ignoring = Datei wird ignoriert
ignore-failed = Die Datei konnte nicht ignoriert werden
composer-busy = Eine andere Änderung läuft noch
composer-amend-head-unknown = Der Commit für Amend ist unbekannt
composer-amend-head-changed = HEAD hat sich geändert, seit du Amend eingeschaltet hast. Schalte es aus und wieder ein, um den aktuellen Commit zu ändern
job-staging = Änderungen werden gestaged
job-unstaging = Änderungen werden unstaged
job-discarding = Änderungen werden verworfen
job-reverting-file = Datei wird revertiert
file-revert-failed = Die Datei konnte nicht revertiert werden
job-reverting-hunk = Hunk wird revertiert
job-committing = Commit wird erstellt
stage-failed = Die Änderungen konnten nicht gestaged werden
stage-embedded-repository = Ein Git-Repository in diesem Repository wurde gestaged
unstage-failed = Die Änderungen konnten nicht unstaged werden
discard-failed = Die Änderungen konnten nicht verworfen werden
hunk-revert-failed = Der Hunk konnte nicht revertiert werden
commit-failed = Der Commit konnte nicht erstellt werden
hunk-not-actionable = Dieser Hunk lässt sich nicht stagen oder verwerfen
discard-title = Diesen Hunk verwerfen?
discard-lines-title = Ausgewählte Zeilen verwerfen?
discard-lines-warning = Die ausgewählten Zeilen werden aus dem Arbeitsbereich entfernt. Du kannst das zurückholen: Verworfene Änderungen werden 14 Tage lang oder bis 500 MB pro Repository aufbewahrt, je nachdem, was zuerst erreicht ist.
discard-warning = Die Änderungen in diesem Hunk werden aus dem Arbeitsbereich entfernt. Du kannst das zurückholen: Verworfene Änderungen werden 14 Tage lang oder bis 500 MB pro Repository aufbewahrt, je nachdem, was zuerst erreicht ist.
composer-amend-warning = Amend schreibt den letzten Commit um
composer-amend-retarget = Aktuellen HEAD verwenden
composer-amend = Amend: letzten Commit ändern
composer-options = Commit-Optionen
composer-push-after = Nach dem Commit pushen
composer-skip-hooks = Git-Hooks überspringen
composer-committing = Commit läuft…
composer-empty-message = Gib eine Zusammenfassung für den Commit ein
composer-nothing-staged = Stage zuerst Änderungen für den Commit
composer-identity-missing = Git hat noch keinen Namen und keine E-Mail-Adresse für deine Commits. Trage sie hier für diesen Commit ein oder speichere sie in den Einstellungen.
composer-author-incomplete = Gib Name und E-Mail-Adresse des Autors ein
composer-author-reset = Autor aus Git verwenden
identity-load-failed = Name und E-Mail für Commits konnten nicht gelesen werden
job-loading-identity = Name und E-Mail für Commits werden geladen
job-loading-message-insights = Stil der Commit-Nachrichten wird ermittelt
message-insights-failed = Der Stil der Commit-Nachrichten konnte nicht ermittelt werden
message-insights-unavailable = Für dieses Repository gibt es keine Hinweise zur Commit-Nachricht.
message-subject-too-long-generic = Die Zusammenfassung ist länger als in diesem Repository üblich.
message-expected-conventional = In diesem Repository folgen Zusammenfassungen meist den Conventional Commits.
message-expected-ticket-prefix = In diesem Repository beginnen Zusammenfassungen meist mit einer Ticketnummer.
message-expected-ticket-suffix = In diesem Repository enden Zusammenfassungen meist mit einer Ticketnummer.
message-subject-too-long = Die Zusammenfassung ist länger als die { $limit } Zeichen, die in diesem Repository üblich sind.
composer-suggestion-line = Vorgeschlagenes Präfix: { $prefix }
composer-unfinished-message = { $operation } läuft. „Continue“ schließt den Vorgang mit der hier gezeigten Nachricht ab, sonst mit der von Git.
composer-unfinished-keeps = { $operation } läuft. „Continue“ schließt den Vorgang ab und behält seine eigene Nachricht.
composer-nothing-staged-label = Nichts gestaged
composer-tab-stash = Stash
composer-fold = Commit-Bereich einklappen
composer-unfold = Commit-Bereich ausklappen
composer-amend-toggle = Amend
composer-describe-toggle = Beschreiben
composer-describe = Aktuellen Commit (@) beschreiben
composer-identity-absent = Name und E-Mail fehlen
composer-identity-enter = Eintragen
composer-commit-push-files = { $count ->
    [one] { $count } Datei committen und pushen
   *[other] { $count } Dateien committen und pushen
}
composer-commit-files = { $count ->
    [one] { $count } Datei committen
   *[other] { $count } Dateien committen
}
discard-selected-lines = { $count ->
    [one] { $count } Zeile ausgewählt
   *[other] { $count } Zeilen ausgewählt
}
