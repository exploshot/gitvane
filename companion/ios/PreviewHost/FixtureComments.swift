extension FixtureWorld {
    static let comments = [
        comment("mira", everything),
        comment("review-bot", botReport),
        comment("ada", broken),
        comment("review-bot", long),
    ]

    static let long = (1...60)
        .map { "\($0). **Finding \($0):** `graph_pages.rs` keeps page \($0) alive longer than needed." }
        .joined(separator: "\n") + "\n\nEnd of the long comment."

    private static func comment(_ author: String, _ body: String) -> CompanionReviewComment {
        CompanionReviewComment(
            author: author, body: body, path: nil, line: nil, thread: nil, resolved: nil,
            createdAt: "2026-12-22T10:02:00Z", id: nil, canReply: false, canResolve: false,
            canEdit: false, canDelete: false)
    }

    static let everything = #"""
        ## Paging review

        Text with **bold**, _italic_, ~~struck~~, `inline code` and a [link](https://example.org/docs/paging?page=2).<br>A second line with H<sub>2</sub>O and x<sup>2</sup>.

        - first level
          - second level
            - third level
        1. one
        2. two

        - [x] benchmarks
        - [ ] documentation

        > A quote over
        > two lines.

        > [!NOTE]
        > Pages are immutable.

        > [!TIP]
        > Ask for one page more.

        > [!IMPORTANT]
        > The cursor belongs to one snapshot.

        > [!WARNING]
        > The old cursor is refused.

        > [!CAUTION]
        > This deletes the cache.

        ```rust
        pub fn page(&self, cursor: Cursor) -> Result<Page, Error> { self.pages.get(cursor) }
        ```

        | Case | Before | After | Where it was measured |
        |:-----|------:|:-----:|-----------------------|
        | first page | 12 ms | 8 ms | the large fixture repository |
        | next page | 3 ms |  | the same |

        ---

        ![Flame graph](https://example.org/flame.png)
        <!-- hidden remark -->
        <details>
        <summary><b>How to reproduce</b></summary>

        Run the *benchmark* twice.

        </details>
        """#

    static let botReport = #"""
        <!-- bot:summary -->
        <h3>Review summary</h3>

        > [!WARNING]
        > **2 problems** need attention before this can be merged.

        <b>Coverage</b> fell by <code>0.4 %</code> in <strong>git-engine</strong>.

        | Check | Result | Time |
        |---|---|---|
        | build | passed | 4 min |
        | tests | **failed** | 11 min |

        <details>
        <summary>Failing tests (2)</summary>

        - `pages::keeps_order`
        - `pages::refuses_old_cursor`

        <details><summary>Log</summary>

        ```
        thread 'pages::keeps_order' failed: expected 200 rows, found 199 after the second page was read
        ```
        </details>
        </details>

        <a href="https://example.org/run/412"><img src="https://example.org/badge.svg" alt="Open the report"></a>

        See the [full report](https://example.org/run/412) or [this](javascript:alert(1)).

        <sub>Made by <em>review-bot</em> · <a href="https://example.org/help">help</a></sub>
        """#

    static let broken = #"""
        This one is **broken: <b>never closed, [a link](, `a tick
        <details>
        <summary>Open and never closed
        ```
        still here
        """#
}
