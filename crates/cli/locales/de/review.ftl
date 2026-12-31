review-draft-saved = Review-Entwurf gespeichert
review-submitted = Review abgeschickt
review-unconfirmed = Ob das Review abgeschickt wurde, ist nicht bestätigt; gleiche den Entwurf ab oder verwirf ihn
review-created = Lokales Review erstellt
review-comment-saved = Kommentar im lokalen Review gespeichert
review-runs-unreadable = nicht lesbare Läufe übersprungen
review-runs-unavailable = Agent-Läufe nicht verfügbar
review-draft-invalid = Die Daten für den Review-Entwurf sind ungültig
review-draft-input-required = Für den Review-Entwurf fehlt --payload oder ein Unterbefehl
review-draft-input-conflict = --payload und ein Unterbefehl für den Review-Entwurf gehen nicht zusammen
review-submission-invalid = Die Daten zum Abschicken des Reviews sind ungültig
review-file-line-required = Datei und Zeile müssen zusammen angegeben werden
review-missing = Das lokale Review wurde nicht gefunden
review-clock-invalid = Die Systemuhr liefert keine gültige Zeit für den Kommentar
review-identity-invalid = Die Angabe zum Review ist ungültig
review-scope-invalid = Der Umfang der Review-Analyse ist ungültig
review-diff-unavailable = Der Diff zum Review ist nicht verfügbar
review-progress-unavailable = Der Fortschritt der Vorberechnung ist nicht verfügbar
review-files-count = { $count ->
    [one] { $count } Datei
   *[other] { $count } Dateien
 }
review-fit-found = im Code gefunden
review-fit-without-head = Für die genauen Zeilen muss der Head-Commit im Repository des aktuellen Ordners vorhanden sein
review-fit-unconnected = nichts gefunden, das damit zusammenhängt
review-fit-unused = nichts gefunden, das es verwendet
review-fit-untested = nichts gefunden, das es testet
review-fit-from = von
review-fit-to = zu
review-fit-at = bei { $place }
review-fit-more = { $count ->
    [one] { $count } weitere Verbindung
   *[other] { $count } weitere Verbindungen
 }
review-auto-remote = Automatische Reviews gibt es nur lokal; stell sie mit gv auf diesem Computer ein
review-auto-account-person = Antigravity braucht für Läufe, die du nicht selbst startest, ein Konto mit API-Key
review-auto-app-note = Die Reviews startet die GitVane-App; gv ändert nur die Einstellungen.
review-auto-cost-note = Reviews laufen über dein eigenes Modellkonto, mit bis zu zwei Agent-Läufen pro Review, und der Code des Pull Requests geht an diesen Modelldienst. Die Einstellungen gelten nur für diesen Computer.
review-anchor-hash-invalid = Die Anfrage für den Anker-Hash ist ungültig
review-reconciliation-invalid = Die Daten zum Abgleichen des Reviews sind ungültig
review-no-open-draft = Der Pull Request hat keinen offenen Review-Entwurf
review-draft-shown = { $count ->
    [one] { $draft } { $revision } ({ $count } Kommentar)
   *[other] { $draft } { $revision } ({ $count } Kommentare)
 }
review-comment-deleted = Review-Kommentar gelöscht
review-draft-discarded = Review-Entwurf verworfen
review-draft-confirmed = Abschicken des Review-Entwurfs bestätigt
review-draft-reopened = Review-Entwurf wieder geöffnet
review-mark-invalid = Die Anfrage für die Review-Markierung ist ungültig
review-mark-count = { $count ->
    [one] { $count } Review-Markierung
   *[other] { $count } Review-Markierungen
 }
review-local-invalid = Die Anfrage zum lokalen Review ist ungültig
review-local-repository-mismatch = Die Anfrage zum lokalen Review meint ein anderes Repository
review-local-vm-unavailable = Keine microVM für lokale Checks verfügbar
review-provider-repository-invalid = Die Angabe zum Repository beim Anbieter ist ungültig
review-provider-submission-invalid = Die Daten zum Abschicken an den Anbieter sind ungültig
review-provider-job-log-invalid = Die Anfrage für das Job-Log ist ungültig
review-confirmation-invalid = Das Token zur Bestätigung ist ungültig
review-confirmation-mismatch = Das Token zur Bestätigung gehört zu anderen Angaben
review-head-changed = Der Head des Pull Requests hat sich vor dem Abschicken geändert
review-action-unavailable = Diese Aktion ist für das Review nicht verfügbar
review-files-base-unknown = Der Anbieter nennt für dieses Review keinen Basis-Commit
review-files-local = lokaler Vergleich
review-files-path-unreadable = Der Pfad zum Repository ist kein UTF-8
review-files-left-out = nicht alle geänderten Dateien sind aufgeführt
review-thread-anchor-invalid = Ein Thread braucht entweder --file oder --line mit --side; --start-line geht nur mit --line
review-body-unreadable = Die Datei mit dem Kommentartext konnte nicht gelesen werden
review-body-empty = Der Kommentartext ist leer
review-body-too-large = Der Kommentartext ist zu lang
review-value-unnamed = Ein Wert des Review-Kommentars hat keinen Namen in der Kommandozeile
review-delete-pending-warning = Auf GitHub wird damit das ganze ausstehende Review samt seinen Entwurfskommentaren gelöscht
