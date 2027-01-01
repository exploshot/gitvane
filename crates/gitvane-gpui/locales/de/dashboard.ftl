dashboard-fetch-all = Fetch für alle
queue-title = Für dich
queue-filter-all = Alle
queue-filter-reviews = Reviews
queue-filter-plans = Pläne und Agents
queue-filter-sync = Sync
queue-label-plan = Plan braucht dich
queue-label-remote = Remote getrennt
queue-label-review = Review angefragt
queue-label-checks = Checks fehlgeschlagen
queue-label-conflicts = Merge-Konflikte
queue-label-agent = Agent fertig
queue-label-agent-asks = Agent fragt
queue-label-agent-needs-you = Agent braucht dich
queue-label-behind = Hinter dem Remote
queue-label-missing = Repository fehlt
relocate-repository = Suchen
queue-empty = Gerade braucht dich nichts.
queue-empty-group = Nichts in dieser Gruppe.
queue-loading = Repositories werden geprüft…
queue-source-pull-requests = Pull Requests
queue-action-inbox = Inbox öffnen
queue-action-failure = Fehler ansehen
queue-action-reconnect = Neu verbinden
queue-action-plan = Plan öffnen
queue-action-runs = Runs öffnen
queue-action-repository = Repository öffnen
queue-footer-loading = Die Zahl der Pull Requests wird geladen
queue-footer-unavailable = Die Zahl der Pull Requests ist nicht verfügbar
queue-connect-line = Verbinde ein Konto, um Pull Requests zu sehen
no-repository-reason = Öffne oder klone zuerst ein Repository.
inbox-empty-reason = Öffne zuerst ein Repository oder verbinde ein Konto.
remove-from-recents = Entfernen
pin-repository = Repository anheften
unpin-repository = Repository lösen
pin-failed = Das Repository konnte nicht angeheftet oder gelöst werden.
pin-dropped = Nicht mehr angeheftet: Die Liste der letzten Repositories ist voll.
pins-load-failed = Die angehefteten Repositories konnten nicht geladen werden.
repositories-title = Repositories
sort-activity = Aktivität
sort-name = Name
state-clean = Clean
state-checking = Wird geprüft
state-stale = Veraltet
state-session-closed = Sitzung beendet
state-session-live = Sitzung offen
activity-title = Aktivität
activity-programmes = Programme
activity-runs = Agent-Runs
activity-programmes-loading = Programme werden geladen…
activity-programmes-failed = Die Programme konnten nicht geladen werden.
activity-runs-failed = Agent-Runs sind nicht verfügbar.
activity-programmes-unloaded = Öffne den Tab Programme, um die Programme zu laden.
activity-programmes-empty = Noch keine Programme.
activity-runs-loading = Agent-Runs werden geladen…
activity-runs-unloaded = Öffne ein Repository, um seine Agent-Runs zu sehen.
activity-runs-empty = Keine Agent-Runs.
activity-active = Aktiv
queue-stale-age = Veraltet, geprüft { $checked_at }
pull-chip = Pull { $count }
state-changed = { $count } geändert
queue-review-text = { $count ->
        [one] { $count } Pull Request wartet
       *[other] { $count } Pull Requests warten
    } auf dein Review
queue-behind-text = { $head } ist { $count } hinter dem Upstream
queue-checks-text = { $title }: { $failed ->
        [one] { $failed } Check fehlgeschlagen
       *[other] { $failed } Checks fehlgeschlagen
    }
queue-plan-text = { $title }: { $needs_you ->
        [one] { $needs_you } braucht dich
       *[other] { $needs_you } brauchen dich
    }
queue-agent-text = { $title } ist fertig
queue-agent-asks-text = { $calls ->
        [one] { $title } möchte ein Tool nutzen
       *[other] { $title } möchte Tools nutzen: { $calls } Aufrufe
    }
queue-footer = { $review ->
        [one] { $review } Pull Request wartet auf dein Review
       *[other] { $review } Pull Requests warten auf dein Review
    } · { $authored ->
        [one] { $authored } gehört dir
       *[other] { $authored } gehören dir
    }
plan-steps = { $done } von { $total } Schritten
