stack-header-left = LINKS
stack-header-right = RECHTS
stack-header-path = PFAD
stack-header-worktree = WORKTREE
stack-header-reason = GRUND
stack-header-files = DATEIEN
stack-header-paths = PFADE
stack-header-name = NAME
stack-header-id = ID
stack-header-trunk = TRUNK
stack-header-nodes = EBENEN
stack-header-overlaps = ÜBERSCHNEIDUNGEN
stack-header-branches = BRANCHES
stack-header-pull-requests = PULL REQUESTS
stack-header-tip = SPITZE
stack-header-branch = BRANCH
stack-header-title = TITEL
stack-header-source = QUELLE
stack-header-base = BASIS
stack-header-pr = PR
stack-header-state = STATUS
stack-header-child = KIND
stack-header-parent = PARENT
stack-header-primary = PRIMÄR
stack-header-current-tip = AKTUELLE SPITZE
stack-header-verdict = BEWERTUNG
stack-header-operation = VORGANG
stack-header-status = STATUS
stack-header-order = NR.
stack-header-action = AKTION
stack-header-head = HEAD
stack-header-current-base = AKTUELLE BASIS
stack-header-stack = STACK
stack-header-entity = ELEMENT
confirmation-token = Token zur Bestätigung: { $token }
stack-overlaps-title = Überschneidungen zwischen Worktrees
stack-overlaps-unavailable = Nicht verfügbare Worktrees
stack-overlaps-truncated = Gekürzte Worktrees
stack-list-title = Stacks
stack-list-repository-unavailable = Repository nicht verfügbar; gezeigt werden die gespeicherten Stacks.
stack-unnamed = Stack ohne Namen
stack-candidates-title = Gefundene Kandidaten
stack-remote-candidates-title = Stack-Kandidaten nur auf dem Remote
stack-remote-candidates-gap = Kandidaten nur auf dem Remote nicht verfügbar: { $reason }
stack-rejections-title = Abgelehnte lokale Stack-Kandidaten
stack-show-title = Stack { $stack } (Trunk { $trunk })
stack-stale-moved = Gespeicherte Spitze weicht vom aktuellen Ref ab: { $branch } (gespeichert { $oid })
stack-stale-missing = Der aktuelle Ref fehlt: { $branch } (gespeichert { $oid })
stack-created = Stack { $stack } erstellt
stack-plan-absent = Kein Entwurf für einen Stack-Plan
stack-plan-discarded = Entwurf des Stack-Plans verworfen
stack-plan-not-discarded = Kein Entwurf für einen Stack-Plan zum Verwerfen
stack-plan-title = Stack-Plan { $name }
stack-plan-source-empty = leer
stack-plan-source-existing = vorhanden { $branch }
stack-plan-source-commits = { $count ->
    [one] { $count } Commit
   *[other] { $count } Commits
 }
stack-plan-valid = Prüfung: in Ordnung
stack-plan-layer = Ebene { $number }: { $fault }
stack-plan-validation = Prüfung: { $line }
stack-bindings-title = Verknüpfungen beim Anbieter
stack-bound = { $count ->
    [one] { $count } Pull Request beim Anbieter mit Stack { $stack } verknüpft
   *[other] { $count } Pull Requests beim Anbieter mit Stack { $stack } verknüpft
 }
stack-deleted = Stack { $stack } gelöscht
stack-preview-title = Vorschau des Restacks
stack-before-title = Aktueller Aufbau
stack-verdicts-title = Bewertung je Ebene
stack-tip-unavailable = nicht verfügbar
stack-conflicts-in = { $branch } hat Konflikte in:
stack-conflicts-more = und { $count } weitere
stack-leaves = { $branch } ist gemergt und verlässt den Stack
stack-operation-line = Vorgang { $operation } für Stack { $stack }: { $state }
stack-restore-points-title = Wiederherstellungspunkte
stack-restored-refs = { $count ->
    [one] { $count } Ref für Vorgang { $operation } wiederhergestellt
   *[other] { $count } Refs für Vorgang { $operation } wiederhergestellt
 }
stack-submission-title = Vorschau zum Einreichen des Stacks
stack-submission-push = Branch pushen
stack-submission-create = Pull Request nach { $branch } erstellen
stack-submission-retarget = Basis auf { $branch } ändern
stack-submission-unstack = aus dem Stack beim Anbieter entfernen
stack-submission-add = in den Stack beim Anbieter aufnehmen
stack-submission-native = Stack beim Anbieter erstellen
stack-submitted = Stack eingereicht, Vorgang { $operation }
stack-land-title = Vorschau zum Mergen des Stacks
stack-land-queue-note = Der Trunk verlangt eine Merge-Warteschlange. Die Bestätigung und jedes spätere land-recover bearbeiten je eine Ebene von unten: Sie verlässt den Stack des Anbieters, die Basis ihres Pull Requests wechselt auf den Trunk und er kommt in die Warteschlange, die ihn mergt. `gv pr dequeue` nimmt einen wartenden Pull Request wieder heraus und hält so das Mergen an.
stack-land-under-way = Das Mergen läuft bereits: #{ $number } ist schon in der Merge-Warteschlange, und die Bestätigung macht von dort weiter.
stack-land-unstack = #{ $number } verlässt den Stack des Anbieters
stack-land-retarget = #{ $number } wechselt die Basis auf den Trunk
stack-land-enqueue = #{ $number } kommt in die Merge-Warteschlange
stack-land-close = #{ $number } wird geschlossen
stack-land-later = (nachdem die Ebene darunter gemergt ist)
stack-land-stops = Dann hält es an: { $reason }
stack-land-result-title = Ergebnis beim Mergen des Stacks
stack-land-recover-with = Mit land-recover fortsetzen: { $failure }
stack-land-unmerged = Einige Pull Requests sind nicht gemergt; land-recover liest sie erneut und stellt bei einer Merge-Warteschlange die nächste Ebene an.
stack-land-recovery-token = Token zum Fortsetzen: { $token }
stack-land-forgotten = Das gemerkte Mergen von Stack { $stack } ist vergessen
stack-land-remembered = Dieser Computer hat sich ein Mergen dieses Stacks gemerkt; die Bestätigung macht dort weiter.
stack-land-merged = Bereits gemergt:{ $numbers }
stack-warning = Warnung: { $warning }
stack-invalid-json = Das JSON des Stacks ist ungültig: { $error }
stack-id-mismatch = Die ID im Stack-JSON passt nicht zur angefragten ID
stack-invalid-links = Das JSON der Anbieter-Verknüpfungen ist ungültig: { $error }
stack-ambiguous-parent = Der Branch hat mehr als einen Parent im Stack; gib --base an
stack-no-remote-candidates = Mit diesem Repository sind keine Stack-Kandidaten verknüpft, die nur auf dem Remote liegen
stack-background-failed = Die Hintergrundaufgabe wurde nicht abgeschlossen: { $error }
stack-submit-token-invalid = Das Token zur Bestätigung des Einreichens ist ungültig
stack-submit-token-mismatch = Das Token zur Bestätigung des Einreichens gehört zu einem anderen Stack
stack-submit-rejected = Das Einreichen hielt bei einem abgelehnten Schreibzugriff an: { $operation }
stack-submit-uncertain = Das Einreichen hielt bei einem ungewissen Schreibzugriff an: { $operation }
stack-submit-operation-missing = Für diesen Stack gibt es kein ungewisses Einreichen
stack-land-token-invalid = Das Token zur Bestätigung des Mergens ist ungültig
stack-land-token-mismatch = Das Token zur Bestätigung des Mergens gehört zu einem anderen Stack
stack-bind-token-invalid = Das Token zur Bestätigung der Verknüpfung ist ungültig
stack-bind-token-mismatch = Das Token zur Bestätigung der Verknüpfung gehört zu einem anderen Stack
stack-update-without-change = Gib entweder ein JSON oder einen Branch an, der als gemergt gilt
stack-adopt-trunk-remedy = Führe es mit dem Trunk-Branch der Suche erneut aus: gv stack adopt { $candidate } --trunk-branch <trunk>
stack-adopt-rewritten-remedy = Wenn das Umschreiben gewollt ist, führe `gv stack sync { $stack } --adopt-rewritten { $branch }` aus
stack-token-without-submit = Token-Optionen gelten nur mit --submit
stack-invalid-plan = Das JSON des Stack-Plans ist ungültig: { $error }
stack-recovery-token-invalid = Das Token zur Bestätigung der Wiederherstellung ist ungültig
stack-recovery-token-stale = Die Bestätigung der Wiederherstellung passt nicht mehr zum Repository
stack-invalid-edge = Das JSON der Stack-Verbindung ist ungültig: { $error }
stack-invalid-choices = Das JSON der Zuordnungen ist ungültig: { $error }
stack-restore-point-missing = Der Wiederherstellungspunkt des Stacks ist nicht verfügbar
stack-restore-point-refused = Der Wiederherstellungspunkt des Stacks lässt sich nicht wiederherstellen
stack-import-session = Für den Import ist keine Anbieter-Sitzung verfügbar
stack-revision = Stand der Stacks: Revision { $revision }
stack-dropped-title = Verworfene Änderungen an Elementen
stack-dropped-reviewed = verworfene Änderung { $id } geprüft: { $reviewed }
stack-branches-title = Branches des Stacks
stack-incomplete-title = Unvollständige Vorgänge an Stacks
stack-recoverable-title = Wiederherstellbare Vorgänge an Stacks
stack-import-preview = { $stacks ->
    [one] { $stacks } Stack
   *[other] { $stacks } Stacks
 } zum Import, nicht importierbar: { $items }
stack-import-none = Keinen Stack eines anderen Tools gefunden
stack-imported = Stacks importiert: { $imported }, umgeschrieben: { $rewritten }
stack-projection = Stack { $stack }, Ketten beim Anbieter: { $count }
stack-navigation = Stack { $stack } Branch { $branch }: { $position } von { $total }
stack-detection = Merge-Erkennung: { $detection }
stack-reparent = Parent wechseln { $branch } -> { $upstream }: { $detection }
stack-refreshed = { $count ->
    [one] { $count } Checkout für Vorgang { $operation } aktualisiert
   *[other] { $count } Checkouts für Vorgang { $operation } aktualisiert
 }
stack-restore-preview = { $count ->
    [one] Vorgang { $operation } wiederherstellen: { $count } Branch
   *[other] Vorgang { $operation } wiederherstellen: { $count } Branches
 }
