job-loading-review-drafts = Ausstehende Review-Kommentare werden geladen
job-saving-review-draft = Ausstehender Review-Kommentar wird gespeichert
job-recovering-review-draft = Ausstehende Review-Kommentare werden aktualisiert
job-deleting-review-draft = Ausstehender Review-Kommentar wird gelöscht
review-drafts-load-failed = Die ausstehenden Review-Kommentare konnten nicht geladen werden
review-draft-save-failed = Der ausstehende Review-Kommentar konnte nicht gespeichert werden
review-draft-marks-failed = Die Bereiche der ausstehenden Kommentare konnten nicht markiert werden
review-draft-delete-failed = Der ausstehende Review-Kommentar konnte nicht gelöscht werden
review-side-tab-pending = Ausstehend
review-pending-empty = Keine ausstehenden Kommentare. Klicke auf eine Diff-Zeile, um einen hinzuzufügen
review-pending-stale = Veraltet
review-pending-on-file = Gehört zur Datei
review-pending-send-on-file = An die Datei senden
review-pending-not-on-file = Nicht an die Datei senden
review-draft-place-failed = Die ausstehenden Kommentare konnten nicht auf die neuen Commits übertragen werden
review-draft-edit-dropped = Ein ausstehender Kommentar wurde entfernt, während du ihn bearbeitet hast
review-draft-kept = Als Entwurf gespeichert. Der Kommentar wird erst gesendet, wenn du dein Review abschickst.
review-unsent-title = Unfertigen Text verwerfen?
review-unsent-summary = Zusammenfassung des Reviews
review-unsent-quick-review = Text des schnellen Reviews
review-unsent-pr-comment = Kommentar zum Pull Request
review-unsent-comment = Entwurfskommentar
review-unsent-warning = Dieser Text ist nicht gespeichert. Wenn du schließt, geht er verloren.
review-unsent-discard = Verwerfen und schließen
review-unsent-keep = Weiter bearbeiten
review-draft-commit-missing = Ein Commit dieses Reviews ist nicht mehr da, wahrscheinlich nach einem Force-Push. Lade das Review neu und versuche es erneut
review-drafts-changed-unsent = Das Review wurde nicht gesendet, weil sich seine Entwurfskommentare geändert haben.
review-drafts-count-failed = Die Entwurfskommentare konnten nicht gezählt werden
review-draft-insert-suggestion = Vorschlag einfügen
review-draft-suggestion-unavailable = Die ausgewählten Zeilen sind im Diff nicht vollständig sichtbar
review-draft-save = Kommentar speichern
review-draft-saving = Wird gespeichert…
review-draft-placeholder = Kommentar schreiben
review-draft-body-required = Schreibe einen Kommentar, bevor du speicherst
review-draft-reconciled = Beim Anbieter nachgesehen
review-draft-recovery-failed = Die ausstehenden Review-Kommentare konnten nicht aktualisiert werden
review-draft-nothing-to-save = Es gibt keinen ausstehenden Kommentar zum Speichern
review-draft-comment-missing = Den ausstehenden Kommentar gibt es nicht mehr
review-draft-busy = Warte, bis die ausstehenden Kommentare aktualisiert sind
review-draft-composer-open = Speichere oder schließe zuerst den Kommentar, den du gerade schreibst
review-draft-not-ready = Die ausstehenden Kommentare sind nicht geladen. Aktualisiere das Review und versuche es erneut
review-pending-unconfirmed = Unklar, ob dein letztes Review angekommen ist. Sieh beim Anbieter nach oder entscheide hier
review-pending-interrupted = Das Abschicken wurde beim letzten Mal unterbrochen. Sieh beim Anbieter nach, bevor du diese Kommentare verwirfst
review-pending-head-moved = Der Head des Pull Requests hat sich geändert. Verwirf diese Kommentare, um den neuen Head zu prüfen
review-pending-reconcile = Beim Anbieter nachsehen
review-pending-confirm = Als gesendet markieren
review-pending-reopen = Zum Bearbeiten wieder öffnen
review-pending-discard = Ausstehende Kommentare verwerfen
review-pending-discard-confirm = Verwerfen bestätigen
review-unsent-commit-message = Commit-Nachricht
review-unsent-issue-comment = Kommentar zum Issue
review-unsent-agent-task = Agent-Aufgabe
review-unsent-flow-text = Flow-Text
review-unsent-pull-request-text = Titel und Beschreibung des Pull Requests
review-unsent-new-pull-request = Neuer Pull Request
review-unsent-creating-pull-request = Ein Pull Request, der gerade erstellt wird
review-unsent-message-rewrite = Neue Commit-Nachricht
review-unsent-patch = Eingefügter Patch
conflict-choices-lost = Deine Konfliktentscheidungen wurden nicht aufbewahrt
review-drafts-go-along = {$count ->
    [one] 1 Entwurfskommentar wird mitgeschickt
   *[other] {$count} Entwurfskommentare werden mitgeschickt
}
review-draft-composer-title = Kommentar zu {$location}
review-pending-edit = Bearbeiten
review-pending-delete = Entfernen
review-pending-edit-save = Speichern
review-pending-edit-placeholder = Ausstehenden Kommentar bearbeiten
review-draft-edit-gone = Dein ungespeicherter Text
review-pending-comments = { $count ->
    [one] { $count } ausstehender Kommentar
   *[other] { $count } ausstehende Kommentare
}
review-names-and-more = { $names } und { $count } weitere
review-choices-lost = { $count ->
    [one] Auf der Festplatte geändert: { $names }. Öffne die Datei in der Konfliktansicht und wähle erneut.
   *[other] Auf der Festplatte geändert: { $names }. Öffne die Dateien in der Konfliktansicht und wähle erneut.
}
