command-fetch = Fetch
command-pull = Pull
command-push = Push
job-fetching = Fetch läuft
job-automatic-fetching = Automatischer Fetch läuft
job-pulling = Pull läuft
job-pushing = Push läuft
job-loading-command-options = Optionen für Fetch, Pull und Push werden geladen
job-saving-command-options = Optionen für Fetch, Pull und Push werden gespeichert
fetch-failed = Der Fetch ist fehlgeschlagen
pull-failed = Der Pull ist fehlgeschlagen
push-failed = Der Push ist fehlgeschlagen
push-hook-rejected = Der Pre-Push-Hook hat den Push abgelehnt
command-options-load-failed = Die Optionen für Fetch, Pull und Push konnten nicht geladen werden
command-options-save-failed = Die Optionen für Fetch, Pull und Push konnten nicht gespeichert werden
command-outcome-invalid = Das Ergebnis des Befehls ist ungültig
credential-warning = Warnung vom Credential-Helper von Git
command-busy = Ein anderer Befehl für das Repository läuft noch
command-options-unavailable = Die Optionen für Fetch, Pull und Push sind noch nicht geladen
command-no-branch-pull = Checke vor dem Pull einen lokalen Branch aus
command-no-branch-push = Checke vor dem Push einen lokalen Branch aus
command-no-remote = Kein Remote eingerichtet. Wähle eines in den Optionen
command-remote-label = Remote
command-prune-label = Gelöschte Remote-Refs entfernen
command-tags-label = Tags herunterladen
command-no-verify-label = Pre-Push-Hook überspringen
command-last-pull = Letzter Pull
command-policy-label = Beim Pull
policy-fast-forward-only = Nur Fast-Forward
policy-merge = Änderungen des Upstreams mergen
policy-rebase = Lokale Commits rebasen
fetch-hint = Lädt neue Commits und Refs herunter, ohne deine Branches zu ändern.
policy-fast-forward-only-hint = Der Pull läuft nur, wenn ein Fast-Forward möglich ist.
policy-merge-hint = Mergt den Upstream in deinen Branch und erzeugt einen Merge-Commit.
pull-hint = Holt den konfigurierten Upstream des aktuellen Branches und integriert ihn.
push-hint = Pusht den aktuellen Branch auf den oben gezeigten Remote-Branch.
push-asks-name = Der Upstream heißt anders als dieser Branch. Wähle, wohin gepusht werden soll.
pull-up-to-date = Bereits aktuell
pull-paused = Der Pull wartet, bis du die Konflikte gelöst hast
pull-cancelled = Pull abgebrochen
fetch-cancelled = Fetch abgebrochen
push-cancelled = Push abgebrochen
pull-left-local-changes = Pull fertig, deine Änderungen ohne Commit liegen beiseite
pull-cancel-failed = Der Pull konnte nicht abgebrochen werden
fetch-cancel-failed = Der Fetch konnte nicht abgebrochen werden
push-cancel-failed = Der Push konnte nicht abgebrochen werden
command-cancel-pull = Pull abbrechen
pull-rebase-hint = Setzt deine lokalen Commits oben auf den Upstream. Bei einem Konflikt bleibt der Branch, wie er war.
pull-detached = Checke vor dem Pull einen lokalen Branch aus.
push-detached = Checke vor dem Push einen lokalen Branch aus.
refusal-missing-upstream = der Branch hat keinen Upstream
refusal-upstream-gone = der Upstream-Branch ist nicht auf dem Remote
push-target-changed = Das Ziel des Pushs hat sich geändert. Prüfe es und pushe erneut.
refusal-detached-head = HEAD ist losgelöst
refusal-dirty-worktree = im Arbeitsbereich gibt es Änderungen ohne Commit
refusal-operation-in-progress = ein anderer Vorgang läuft
refusal-diverged = lokaler Branch und Upstream sind auseinandergelaufen
refusal-head-changed = HEAD hat sich während des Pulls geändert
refusal-unrelated-histories = beide Verläufe haben nichts gemeinsam
push-tracking-ref-stale = Der Push hat geklappt, aber der lokale Remote-Tracking-Ref ist veraltet. Ein Fetch aktualisiert ihn.
reason-host-key = dem Host-Schlüssel wird nicht vertraut
reason-unreachable = der Host war nicht erreichbar
reason-ssh-key = der SSH-Schlüssel wurde nicht akzeptiert
reason-sign-in = die Anmeldung wurde verweigert
toolbar-commit = Committen
branch-menu = Branch-Aktionen
network-menu = Aktionen für das Remote-Repository
menu-new-branch = Neuer Branch…
menu-rebase-interactive = Interaktiver Rebase…
menu-compare-with-current = Mit aktuellem Commit vergleichen
compare-needs-revisions = Gib beide Revisionen zum Vergleichen ein
compare-revision-too-long = Diese Revision ist zu lang
compare-needs-commit = Wähle einen Commit, der mit dem aktuellen HEAD verglichen wird
menu-delete-branch = Branch löschen…
view-history = Verlauf
view-menu = Weitere Ansichten des Repositories
view-prs = PRs
switch-repository = Repository wechseln
switcher-checkout = Branch auschecken
branch-switcher-hint = Lokale Branches · ist ein Branch in einem Worktree offen, öffnet sich dieser.
remotes-switcher-tooltip = Remotes
branch-detached = losgelöst
branches-label = Branches
no-remotes = Keine Remotes
no-branches = Keine Branches
rejected-push-title = Der Push braucht deine Aufmerksamkeit
rejected-push-loading = Der Remote-Branch wird verglichen…
rejected-push-unknown = Der Remote-Branch konnte nicht verglichen werden.
rejected-push-own = Die Commits auf dem Remote sind nur ältere Fassungen deiner eigenen Commits. Es gehen keine Commits verloren.
rejected-push-pull = Pullen und erneut pushen
rejected-push-overwrite = Remote-Branch überschreiben
rejected-push-pull-own = Damit kommen die älteren Fassungen deiner Commits zurück.
rejected-push-default-branch-unknown = GitVane konnte nicht erkennen, ob das der Standard-Branch ist. Deshalb lässt er sich nicht überschreiben.
rejected-push-expand-first = Es gingen mehr Commits verloren, als unten stehen. Klappe zuerst die Liste aus.
rejected-push-no-provider = kein Anbieter verfügbar
rejected-push-not-linked = dieses Repository ist mit keinem angemeldeten Anbieter verknüpft
rejected-push-unverified = die Verknüpfung zum Anbieter konnte nicht geprüft werden. Prüfe die Anmeldung
rejected-push-no-target = Pull ist nicht verfügbar: Der Remote-Branch und der Commit konnten nicht ermittelt werden.
rejected-push-unsupported = Bei diesem Anbieter lässt sich der Schutz von Branches nicht prüfen
rejected-push-pull-with = Pullen mit
rejected-push-merge = Merge
rejected-push-rebase = Rebase
rejected-push-remote-changed = Der Remote-Branch hat sich noch einmal geändert. Sieh dir die neuen Commits an, bevor du es erneut versuchst.
rejected-push-ff-only = In Git ist pull.ff=only eingestellt. Auseinandergelaufene Branches lassen sich damit nicht pullen.
command-unshallow = Ganzen Verlauf holen
history-cut-row = Ältere Commits fehlen hier: Dieses Repository ist shallow
history-cut-load-failed = Es konnte nicht geprüft werden, wo der Verlauf beginnt
push-refused = { $reason } Prüfe die Regeln des Servers für diesen Branch, oder pushe auf einen anderen Branch und öffne einen Pull Request.
pull-done = Pull beendet: {$status}
pull-refusal = Pull abgelehnt: {$reason}
push-done = { $branch } nach { $remote } gepusht
push-ignored-hook = Der Hook „{ $path }“ wurde ignoriert, weil er nicht ausführbar ist.
command-options-of = Optionen für {$label}
rejected-push-deleted = { $remote }/{ $branch } gibt es nicht mehr.
rejected-push-protected = {$remote} schützt {$branch}. Verwende stattdessen einen Pull Request.
rejected-push-policy = Einstellung von Git für Pull: { $policy }
outcome-unknown-history = { $operation }: keine Antwort. Vielleicht läuft es noch auf dem anderen Computer. Prüfe den Verlauf, bevor du es wiederholst.
outcome-unknown-changed-files = { $operation }: keine Antwort. Vielleicht läuft es noch auf dem anderen Computer. Prüfe die geänderten Dateien, bevor du es wiederholst.
push-to-target = Nach { $target } pushen
push-publish-as = Als { $target } veröffentlichen
remotes-count = { $count ->
    [one] { $count } Remote
   *[other] { $count } Remotes
}
pull-upstream-line = Upstream-Ref: { $upstream }
pull-previous-line = Vorheriger Commit: { $oid }
pull-fetched-line = Geholter Commit: { $oid }
git-stopped-silent = Git wurde mit Status { $status } beendet und nannte keinen Grund. Versuche es erneut.
sign-in-refused-line = { $host } hat die Anmeldung abgelehnt. Verbinde das Konto neu oder prüfe seinen Zugriff.
sign-in-refused-account = { $host } hat die Anmeldung als { $account } abgelehnt. Verbinde das Konto neu oder prüfe seinen Zugriff.
fetch-updates = { $count ->
    [one] { $count } Ref aktualisiert
   *[other] { $count } Refs aktualisiert
}
fetch-done-line = Fetch von { $remote }: { $updates }
rejected-push-yours = { $count ->
    [one] { $remote }/{ $branch } hat { $commits }, den du nicht hast.
   *[other] { $remote }/{ $branch } hat { $commits }, die du nicht hast.
}
rejected-push-lost = { $count ->
    [one] { $commits } geht auf dem Remote verloren, was sich hier nicht rückgängig machen lässt.
   *[other] { $commits } gehen auf dem Remote verloren, was sich hier nicht rückgängig machen lässt.
}
rejected-push-loss-unknown = Wie viel auf { $remote }/{ $branch } verloren ginge, ist nicht bekannt.
rejected-push-loss-at-least = { $count ->
    [one] Mindestens { $commits } geht auf { $remote }/{ $branch } verloren.
   *[other] Mindestens { $commits } gehen auf { $remote }/{ $branch } verloren.
}
rejected-push-older = Ältere Commits fehlen hier: hole zuerst den ganzen Verlauf.
commits-over-limit = mehr als { $limit } Commits
commits-counted = { $count ->
    [one] { $count } Commit
   *[other] { $count } Commits
}
rejected-push-commit-lost = { $oid }  { $subject } · { $author } · ginge verloren
rejected-push-default = { $branch } ist der Standard-Branch auf { $remote }. Nutze stattdessen einen Pull Request.
rejected-push-unprotected-unknown = GitVane konnte nicht prüfen, ob dieser Branch geschützt ist: { $reason }
commits-more-over-limit = mehr als { $count } weitere Commits
commits-more = { $count ->
    [one] { $count } weiterer Commit
   *[other] { $count } weitere Commits
}
rejected-push-listed = Nur die ersten { $limit } Commits, die verloren gingen, sind aufgelistet. Überschreiben verwirft alle.
push-locks-host = Die Sperren auf { $host } konnten nicht geprüft werden: { $reason }
push-locks = Die Sperren konnten nicht geprüft werden: { $reason }
