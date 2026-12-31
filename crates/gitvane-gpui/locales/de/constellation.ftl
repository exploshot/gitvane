job-loading-constellation = Review wird analysiert
constellation-load-failed = Die Review-Analyse konnte nicht geladen werden
review-mode-files = Dateien
review-mode-constellation = Konstellation
constellation-fit = An Inhalt anpassen
canvas-zoom-reset = Zoom auf 100 % zurücksetzen
constellation-fit-width = Anpassen
constellation-fit-width-hint = Den offenen Stack auf die Breite der Fläche anpassen
constellation-previous = Vorheriger Knoten
constellation-next = Nächster Knoten
constellation-absent = Für diesen Pull Request gibt es keine Review-Analyse
constellation-failed = Die Review-Analyse konnte nicht vorbereitet werden
constellation-analyse = Analysieren
constellation-unlinked = Mit dem Repository dieses Pull Requests ist kein lokales Repository verknüpft
constellation-unlinked-detail = Öffne das Repository einmal, damit es verknüpft werden kann, und analysiere dann erneut
constellation-open-repository = Repository öffnen
constellation-retry = Erneut versuchen
constellation-failed-detail = Aktualisiere das Review, um es erneut zu versuchen
constellation-reviewed-expand = ▸ Ausklappen
constellation-fold-open = ▾ Einklappen
constellation-hunk-collapse = ▴ Weniger Zeilen zeigen
constellation-note-pending = Ausstehend
constellation-linked = {$hunks ->
    [one] {$hunks} verknüpfter Hunk
   *[other] {$hunks} verknüpfte Hunks
}
review-mode-fit = Zusammenhang
fit-found-in-code = im Code gefunden
fit-this-side = Diese Seite
fit-loading = Zusammenhang der Änderungen wird gelesen
fit-no-changes = Keine Änderungen zum Anzeigen
fit-close = Schließen
fit-failed = Der Zusammenhang der Änderungen konnte nicht gezeigt werden
fit-working-folder = Arbeitsordner
fit-save-failed = Die Vorschläge konnten nicht gespeichert werden
fit-ask = KI-Hilfe fragen
fit-asking = KI-Hilfe wird gefragt, was sonst noch zusammengehört
fit-ask-failed = Es konnten keine Vorschläge geholt werden
fit-confirm = Bestätigen
fit-remove = Entfernen
fit-open-first = Erste Stelle öffnen
fit-open-second = Zweite Stelle öffnen
fit-said-by-agent = vom Agent genannt
fit-confirmed = vom Agent genannt, von dir bestätigt
fit-none-suggested = Kein Vorschlag vorhanden
fit-more = {$count ->
    [one] {$count} weitere Verbindung
   *[other] {$count} weitere Verbindungen
}
constellation-analysing-resolving = Review wird analysiert: Pull Request wird ermittelt
constellation-analysing-preparing = Review wird analysiert: Repository wird vorbereitet
constellation-analysing-ordering = Review wird analysiert: Änderungen werden sortiert
constellation-analysing-building = Review wird analysiert: Stacks werden gebildet
constellation-analysing-saving = Review wird analysiert: Stacks werden gespeichert
constellation-analysing-reading = Review wird analysiert: Geänderte Dateien werden gelesen
constellation-show-hunks = { $count ->
    [one] ▸ { $count } Hunk anzeigen
   *[other] ▸ Alle { $count } Hunks anzeigen
}
constellation-stack-hunks = { $count ->
    [one] { $count } Hunk in diesem Stack
   *[other] { $count } Hunks in diesem Stack
}
constellation-open-diff = Ganzen Datei-Diff öffnen
constellation-show-lines = { $count ->
    [one] ▾ { $count } weitere Zeile anzeigen
   *[other] ▾ { $count } weitere Zeilen anzeigen
}
relation-uses = nutzt
relation-imports = importiert
relation-tests = testet
relation-generated = erzeugt
relation-configures = konfiguriert
relation-sibling = Nachbar
fit-part-count = { $count ->
    [one] { $count } Teil
   *[other] { $count } Teile
}
fit-link-from = von { $step } · { $relation }
fit-link-to = zu { $step } · { $relation }
fit-gap-unconnected = Nichts gefunden, das diesen Teil verbindet
fit-gap-unused = Nichts gefunden, das diesen Teil nutzt
fit-gap-untested = Nichts gefunden, das diesen Teil testet
fit-dropped-count = { $count ->
    [one] { $count } Vorschlag nicht angezeigt: Stelle oder Text nicht gefunden
   *[other] { $count } Vorschläge nicht angezeigt: Stelle oder Text nicht gefunden
}
