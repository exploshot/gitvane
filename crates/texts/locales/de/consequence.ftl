consequence-signatures-lost = { $commits ->
    [one] { $commits } signierter Commit verliert seine Signatur.
   *[other] { $commits } signierte Commits verlieren ihre Signatur.
}
consequence-branches-above = Branches, die auf umgeschriebenen Commits aufbauen, behalten die alten: { $branches }.
consequence-more-branches = { $rest } weitere
consequence-branch-and-more = { $branch } und { $rest } weiteren
consequence-landed = { $branch } ist als { $commit } auf { $target } gelandet: „{ $subject }“.
consequence-nothing-lost = Es gehen keine Commits verloren: Ein anderer Branch, ein Tag oder HEAD hält sie.
consequence-commits-lost = { $commits ->
    [one] { $commits } Commit wäre nirgendwo sonst erreichbar.
   *[other] { $commits } Commits wären nirgendwo sonst erreichbar.
}
consequence-commits-lost-capped = Mindestens { $commits } Commits wären nirgendwo sonst erreichbar.
consequence-merged = Gemergt: ja.
consequence-not-merged = Gemergt: nein.
consequence-merged-unknown = Gemergt: nicht bekannt.
consequence-published = Veröffentlicht: ja.
consequence-not-published = Veröffentlicht: nein.
consequence-tag-commit-kept = Der getaggte Commit bleibt auch ohne diesen Tag erreichbar.
consequence-tag-commit-lost = Nichts anderes erreicht den getaggten Commit.
consequence-tag-commit-unknown = Ob das getaggte Objekt erreichbar bleibt, ist nicht bekannt.
consequence-stash-files = { $files ->
    [one] { $files } Datei ist in diesem Stash.
   *[other] { $files } Dateien sind in diesem Stash.
}
consequence-stash-files-capped = Mindestens { $files } Dateien sind in diesem Stash.
consequence-stash-only-copy = Kein Branch oder Tag enthält diese Änderungen: Das ist die einzige Kopie.
consequence-stash-also-held = Ein Branch oder Tag enthält diesen Commit ebenfalls.
consequence-files = { $files ->
    [one] { $files } Datei, { $bytes } Bytes auf der Festplatte.
   *[other] { $files } Dateien, { $bytes } Bytes auf der Festplatte.
}
consequence-files-capped = Mindestens { $files } Dateien, { $bytes } Bytes auf der Festplatte.
consequence-files-kept = Eine Kopie bleibt unter „Verworfene Änderungen“.
consequence-files-lost = { $lost ->
    [one] Es kann keine Kopie behalten werden: { $lost } Datei wäre endgültig weg.
   *[other] Es kann keine Kopie behalten werden: { $lost } Dateien wären endgültig weg.
}
consequence-files-partly-lost = { $lost ->
    [one] { $lost } Datei kann nicht gesichert werden und wäre endgültig weg; eine Kopie der übrigen bleibt unter „Verworfene Änderungen“.
   *[other] { $lost } Dateien können nicht gesichert werden und wären endgültig weg; eine Kopie der übrigen bleibt unter „Verworfene Änderungen“.
}
rewrite-check-capped = Nur die neuesten { $checked } Commits wurden geprüft; keiner davon ist auf einem Remote. Ältere Commits könnten schon veröffentlicht sein.
rewrite-check-incomplete = Nicht alle Remote-Branches konnten geprüft werden. Diese Commits könnten schon auf einem Remote sein.
rewrite-commits-on-branch = { $commits } auf { $branch }
rewrite-default-branch = Standard-Branch: Ein Revert ist sicherer, andere könnten das schon haben.
rewrite-own-commits = Das sind deine Commits.
rewrite-others-may-have = Andere könnten diese Arbeit schon haben.
rewrite-published-one = 1 Commit ist schon auf { $places }.
rewrite-published = { $commits } Commits sind schon auf einem Remote ({ $places }).
rewrite-published-capped = Mindestens { $commits } Commits sind schon auf einem Remote ({ $places }).
rewrite-needs-overwrite = Beim Umschreiben muss das Remote überschrieben werden.
rewrite-last-fetch = Letzter Fetch: { $age }.
rewrite-last-fetch-unknown = Letzter Fetch unbekannt.
