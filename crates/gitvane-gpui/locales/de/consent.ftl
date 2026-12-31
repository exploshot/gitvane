consent-title = GitVane auf dem Remote-Host installieren?
consent-preparing = Vorschau der Installation wird vorbereitet…
consent-approve = Freigeben
consent-decline = Ablehnen
consent-host = Host
consent-user = Benutzer
consent-port = Port
consent-host-key = Host-Schlüssel
consent-proxy-command = Proxy-Befehl
consent-proxy-jump = Jump-Host
consent-artifact = Daemon
consent-resources = Ressourcendateien
consent-staging = Staging-Pfad
consent-prepare-failed = Die Vorschau der Installation konnte nicht vorbereitet werden
consent-approve-failed = Die Freigabe der Installation konnte nicht gespeichert werden
consent-decline-failed = Die Installation konnte nicht abgelehnt werden
consent-cleanup-failed = Eine Remote-Sitzung wurde nicht sauber beendet
remote-known-hosts-unavailable = Die bekannten SSH-Hosts sind nicht verfügbar
remote-resources-unavailable = Die Dateien für die Remote-Installation sind nicht verfügbar
consent-protocol = Protokollversion
consent-digest = SHA-256-Prüfsumme
consent-size = Größe
consent-copy-digest = Prüfsumme kopieren
consent-cleanup = Aufräumen des Staging-Bereichs
consent-resource-prefix = Ressource
consent-bytes = {$length ->
    [one] {$length} Byte
   *[other] {$length} Bytes
}
consent-cleanup-removed-and-may-remain = Zwischendateien auf dem Host werden entfernt, sobald der Daemon startet. Nach einem abgebrochenen Upload musst du sie eventuell selbst löschen.
consent-cleanup-removed = Zwischendateien auf dem Host werden automatisch entfernt, sobald der Daemon startet.
consent-cleanup-may-remain = Es ist nicht sicher, dass Zwischendateien auf dem Host nach dem Start entfernt werden, und ein abgebrochener Upload kann den Zwischenordner zurücklassen.
consent-cleanup-none = GitVane garantiert nicht, dass Zwischendateien je vom Host entfernt werden.
consent-remembered = GitVane fragt erneut, wenn sich Host-Key, Benutzer oder Daemon ändern.
consent-one-connection = Der Host-Key konnte nicht gelesen werden. Die Freigabe gilt daher nur für diese Verbindung, und GitVane fragt beim nächsten Mal erneut.
consent-scope-line = Mit der Freigabe dürfen GitVane und die von dir gestarteten Agents Befehle auf { $destination } ausführen. { $lifetime }
