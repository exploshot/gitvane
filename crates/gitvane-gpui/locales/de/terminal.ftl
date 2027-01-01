terminal-new-tab = Neuer Tab
terminal-shell-missing = Für dein Benutzerkonto ist keine nutzbare Login-Shell eingerichtet
terminal-directory-unavailable = Dieser Ordner ist nicht mehr verfügbar
terminal-pty-failed = Ein Pseudo-Terminal konnte nicht geöffnet werden
terminal-spawn-failed = Die Shell konnte nicht gestartet werden
terminal-ended = Die Shell in diesem Tab ist beendet
terminal-ended-at-once = Die Shell hat sich sofort beendet
terminal-input-queue-full = Es wartet noch zu viel getippter Text auf den Versand
terminal-search-invalid = Diese Suche konnte nicht ausgeführt werden
terminal-invalid-grid-size = Diese Größe geht für das Terminal nicht
terminal-text-requires-confirmation = Bestätige zuerst das Einfügen
terminal-paste-too-large = Der eingefügte Text ist zu lang für eine Vorschau
terminal-running-program-unknown = Ein laufendes Programm (nicht prüfbar)
terminal-shell-failed = Die Shell wurde unerwartet beendet
terminal-close-tab-warning = In diesem Tab läuft noch ein Programm. Wenn du ihn schließt, wird es beendet.
terminal-close-and-discard-warning = Beim Schließen werden die Programme in dieser Liste beendet, und der nicht gesendete Text darin geht verloren.
terminal-not-running = Die Shell läuft nicht
terminal-paste-title = Mehrere Zeilen einfügen?
terminal-paste-warning = Sieh dir den Text an, bevor er ins Terminal geht.
terminal-paste-confirm = Einfügen
terminal-paste-suspicious-warning = Der Text enthält ein Zeichen, das unsichtbar ist oder die Leserichtung ändert.
terminal-search-placeholder = Im Terminal suchen
terminal-search-close = Suche schließen
terminal-unavailable-no-repository = Öffne ein Repository, um das Terminal zu nutzen
terminal-unavailable-remote = Für ein Remote-Repository gibt es hier kein Terminal
terminal-agent-folder-notice = Ein Agent arbeitet auf diesem Computer in diesem Ordner.
terminal-unavailable-agent-folder = Kein Terminal für diesen Agent-Ordner: Sein Run läuft in einer microVM oder ist noch nicht geladen
terminal-tabs-full = Mehr Terminal-Tabs gehen nicht. Schließe zuerst einen.
removal-closes-terminal = Terminal-Tabs in diesem Ordner werden vor dem Entfernen geschlossen, auch wenn das Entfernen dann fehlschlägt.
terminal-input-rejected = Das Terminal hat diese Eingabe nicht angenommen
terminal-agent-run-notice = Ein Agent arbeitet auf diesem Computer in diesem Repository.
terminal-vm-shared-notice = Der Agent kann lesen, was du hier tippst, und diese Shell kann seine Anmeldung lesen. Gib hier keine Secrets ein.
terminal-quit-title = Im Terminal laufen noch Programme
terminal-quit-warning = Wenn du das Fenster schließt, werden alle Programme in den Terminal-Tabs beendet.
terminal-quit-confirm = Alle schließen
terminal-quit-and-discard-warning = Beim Beenden stoppen alle Programme in dieser Liste, und der oben genannte, nicht gesendete Text geht verloren.
terminal-link-path-refused = Dieser Pfad liegt außerhalb des Repositories. Deshalb wurde der Link nicht geöffnet
terminal-panel-height-load-failed = Die Größe des Terminal-Bereichs konnte nicht geladen werden
terminal-panel-height-save-failed = Die Größe des Terminal-Bereichs konnte nicht gespeichert werden
terminal-vm-no-image-support = Dieses Image hat kein Terminal
terminal-vm-run-not-ready = Ein Terminal gibt es nur, solange der Agent läuft
terminal-vm-run-ended = Der Run ist beendet
terminal-vm-busy = Dieser Run hat schon ein Terminal
terminal-vm-shell-failed = Die virtuelle Maschine konnte keine Shell starten
terminal-vm-none = Dieser Run hat keine virtuelle Maschine
terminal-vm-other-process = Dieser Run gehört zu einem anderen GitVane-Prozess
terminal-exited-message = Mit Code {$code} beendet
terminal-signaled-message = Durch Signal {$signal} beendet
terminal-search-match-count = {$index} von {$total}
terminal-watch-notice = Ausgabe des Runs, nur zum Lesen.
terminal-watch-ended = Der Run schreibt nicht mehr
terminal-run-taken-over = Der Run wurde in ein GitVane-Terminal übernommen. Setze ihn dort fort
terminal-close-before-giving-back = Schließe zuerst die Terminal-Tabs im Ordner dieses Runs
terminal-rename-tab = Tab umbenennen
terminal-paste-lines = { $count ->
    [one] Das fügt { $count } Zeile ins Terminal ein.
   *[other] Das fügt { $count } Zeilen ins Terminal ein.
}
terminal-paste-invisible = { $count ->
    [one] { $count } Zeichen ändert die Leserichtung oder ist unsichtbar.
   *[other] { $count } Zeichen ändern die Leserichtung oder sind unsichtbar.
}
terminal-removal-running = { $closes } Dort läuft: { $programs }.
