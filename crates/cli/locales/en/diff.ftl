diff-none = No differences.
diff-hunks-title = Hunks
diff-hunks-header-id = ID
diff-hunks-header-header = HEADER
diff-lfs-here = on this computer
diff-lfs-absent = not downloaded
diff-lfs-damaged = damaged
diff-lfs-file = Git LFS file, { $size }, { $state }
diff-files-changed = {$count ->
    [one] {$count} file changed
   *[other] {$count} files changed
}
diff-insertions = {$count ->
    [one] {$count} insertion(+)
   *[other] {$count} insertions(+)
}
diff-deletions = {$count ->
    [one] {$count} deletion(-)
   *[other] {$count} deletions(-)
}
diff-showing = Showing { $shown } of { $total } changed files
uasset-class = Class: { $value }
uasset-engine = Engine version: { $value }
uasset-unknown = unknown
uasset-thumbnail = Thumbnail: { $kind }, { $bytes } bytes
uasset-no-thumbnail = No thumbnail in this asset
uasset-dependencies = Dependencies
uasset-imports = Imports
uasset-exports = Exports
uasset-list = { $label }: { $count }
uasset-changed = { $label }: { $added } added, { $removed } removed
uasset-not-listed = { $label }: not listed, the table is too large or unreadable
uasset-file-missing = This file is no longer in the working tree
uasset-not-a-file = This path is not a regular file
uasset-object-missing = The stored contents of this file are not in the repository
uasset-unreadable = This file cannot be read on this computer
uasset-not-a-package = Not an Unreal package
uasset-unversioned = Unversioned package, not previewed
uasset-cooked = Cooked package, not previewed
uasset-malformed = Could not read this Unreal package
uasset-too-large = Unreal asset too large to preview
uasset-lfs-absent = Git LFS content not downloaded
uasset-lfs-damaged = The Git LFS object is damaged
uasset-unsupported-version = This Unreal version is not supported yet (file version { $legacy }, UE4 { $object }, UE5 { $objectue5 })
