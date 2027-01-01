multiplan-approved = Approved { $pr } at revision { $revision }
multiplan-read = Read { $pr } at revision { $revision }
multiplan-deleted = Deleted { $id }
multiplan-question-count = { $count ->
    [one] { $count } question
   *[other] { $count } questions
 }
multiplan-shared-cut-line = a member shares more plans than can be shown; the rest is left out
multiplan-shared-unreadable = the programmes of your spaces could not be read: { $error }
multiplan-presence-nobody = nobody else is here
multiplan-presence-typing = typing
multiplan-presence-unanswered = members of your spaces are not listed: answer whether to share your presence (setting presence.showPointer)
multiplan-presence-off = members of your spaces are not listed: presence sharing is off (setting presence.showPointer)
multiplan-presence-relay = members of your spaces reachable only through the relay are not listed
multiplan-presence-unreached = not reached: { $peer }: { $error }
multiplan-presence-peer = a peer
