# Desktop and Kobo acceptance tests

Use the **OkuuManga** pixel-book icon on the Windows Desktop. Create the test archive with `cargo run --locked -p okuu-cli -- hardware-fixture out/sample`. It writes `okuu-clara-bw-test-source.cbz`, which contains two labeled chapters and a double-page spread.

Use **OkuuManga USB Test** as the volume display title and **1** as the volume number so it is easy to find on the reader. In **Settings**, use **Kobo Clara BW**, **Split into 2 pages**, and the default **.kepub.epub** suffix. In **Library**, use **Right-to-Left (Manga)**. These choices define the expected page sequence below.

| Check | Action | Pass when |
| --- | --- | --- |
| 1. Desktop launch | Open **OkuuManga** from the Windows Desktop. | The Desktop icon shows the pixel book on a vermilion tile. The app opens to Library and offers Library, Discover, My Reader and Settings. |
| 2. Import and convert | In **Library**, import the test CBZ, enter the test title and volume number, choose **Save volume settings**, then **Convert**. | The sample has no volume number in its filename, so you can assign it manually. One test volume appears with six output pages. Its status reaches **Converted — ready for Kobo**, and the source CBZ is intact. |
| 3. USB discovery | Connect the reader with a USB data cable, tap **Connect** on its screen, then open **My Reader** and choose **Refresh readers**. | The app shows **Kobo Clara BW**, firmware and available space. |
| 4. Review the transfer | Select only the test volume, leave **Remove finished OkuuManga books** unchecked and choose **Preview sync**. | **Send to Kobo** lists exactly the test volume. The destination ends in `.kepub.epub` under `OkuuManga/`. There are no removals or interrupted transfers to reset, and enough free space. |
| 5. Apply the reviewed sync | Choose **Apply reviewed sync** once. | The app reports **Transfer complete**. One complete KEPUB exists at the reviewed path and matches the local conversion. Existing titles stay on the reader. |
| 6. Index and read | Safely eject the Kobo through Windows, unplug the cable, let the reader finish importing, then open the test title from **My Books**. | One copy of **OkuuManga USB Test** appears and opens. Reading forward shows **C → 1 → R → L → 2 → 3**. The right half of the spread precedes the left, and both are readable. |
| 7. Resume reading | Return to the page labeled **2**, leave the book for **My Books**, then reopen it. | The Kobo returns to **2** with the same title and page content. |
| 8. Reconnect and repeat | Reconnect, tap **Connect**, refresh My Reader, select the same volume and preview again with the same settings. | The app reports that the book is up to date. The preview schedules zero copies and zero removals. The reader keeps one copy and its saved position. |

## Clean installations

| Platform | Check |
| --- | --- |
| Apple Silicon Mac | Download the release disk image, copy OkuuManga to Applications and open it. Import and convert the sample. Restart the app, preview and apply the USB transfer, then eject from Finder. Open the book on the Kobo and verify the page sequence and saved reading position described above. |
| Windows x64 without WebView2 | Start with a clean VM that lacks the WebView2 Runtime and has an internet connection. Run the release installer, verify that it installs the runtime and launches OkuuManga, then convert the sample. Restart and reopen the converted book. |

Record the app version, OS version and result. For the physical reader check, include the Kobo model and firmware.

## Library selection and transfer review

| Action | Expected result |
| --- | --- |
| In Library, focus a volume checkbox and press Space twice. Repeat in **Series grid** and in both themes. | The conversion button stays beside the view controls. Its count changes, the checkbox stays in place and the button becomes available when a volume is checked. |
| Select a book with the window wide, then narrow the window. | **Page preview** names the selected source directly below the list. On a wide window, **Book details** begins alongside the list. Both panels remain accessible at the narrow width. |
| On a simulated Kobo, select two local books under **Send from Library**. Open an action’s **?** and dismiss it with Escape. | The cards show the matching Library artwork and both selected titles appear. Opening help leaves the selection and the reader files intact. |
| Preview both titles, deselect one, preview again and apply. Restart the app. | Changing the selection clears the first preview. The second lists the one book to copy. Its KEPUB matches the local export, all other reader files are intact and the sent title appears in the reader’s transfer history after restart. |

## Discover and interrupted operations

- A completed Discover download appears once in Library. **Open in Library** selects that chapter. During a transfer, Discover shows saved bytes and a percentage when the total is known.
- Restarting the app resumes a download from its verified checkpoint. A timed provider pause shows its reason and retry time. An access denial waits for an explicit retry.
- An interrupted USB transfer can be previewed again on the same reader. The app verifies the staged data before finishing. A stale selection or insufficient space blocks the reviewed operation. These interruption cases use simulated readers.

## Existing books and other readers

| Action | Pass when |
| --- | --- |
| Open **My Reader** with a Kobo connected. | Installed books from outside OkuuManga are searchable. A chapter or cloud-only catalog entry does not create a second book. The catalog shows the status and percentage supplied by the reader. |
| Choose **Rename reader**, enter a name, then restart and connect that reader with a second reader of the same model. | The selected reader keeps its name on this computer. Each device can have its own name. Clearing one name restores its model label. |
| Under **Send from Library**, select a previously sent volume and preview it again. | **Previously sent from this Library** shows whether the reader indexed the volume and its reading percentage. An identical copy produces an empty preview and disables **Apply reviewed sync**. |
| Open **Organization suggestions**, review a proposed group and cancel. | The preview displays the current and proposed title, series and number for each book. Cancel returns to the catalog. |
| Switch between **List** and **Grid** using the keyboard in light and dark. | Both views show the same books, cover art, reading progress, group counts and review actions. A missing cover shows the pixel-book icon. Cancel returns keyboard focus to the group you opened. |
| Use **Check opening pages** on two numbered books with an uncertain series. | A matching embedded series or corroborated opening title can produce a proposal. The review identifies the source. A shared author alone, conflicting series, duplicate numbers or a title found only on page four cannot establish a group. Preview preserves the reader files, catalog and bookmarks. |
| On a test reader, review an individual edit or group and choose **Apply on Kobo**. | A backup is saved on the computer. Reopening the catalog shows the new titles and series. Book files, bookmarks and reading progress retain their previous values. A stale review requires a fresh preview. |
| Select a saved **Series** and page through both **List** and **Grid**. | Chapters follow their numeric series positions across pages, including zero, fractional chapters and those with an unknown volume. Equal positions retain title order. Unnumbered books follow the numbered ones. Selecting **All series** restores title order. |
| Choose **Open reader folder** for another mounted reader. | The app lists recognizable book files and identifies unavailable progress. **Save in OkuuManga** persists reviewed labels locally. **Copy a book here** verifies a copied file, recognizes an identical copy and reports conflicting names. |

## Collections, author credits and safe eject

| Action | What to check |
| --- | --- |
| Open **Series** and drill into a saved series, then return and open **No series**. | Cover stacks show member counts. A numbered series opens in numeric order. Unfiled titles are reachable. Back returns focus to the originating shelf. |
| Open **Collections**, then **All books**. | Collections show their saved members, including empty shelves. All books shows the flat catalog. Selecting a view and restarting restores that view and the last List or Grid choice. |
| Open **Edit** far down the grid or list. Tab through the fields, preview a new title, go back and press Escape. Then repeat and approve. | The same card stays in place through editing, preview and cancellation. The preview names the changed fields and their old and proposed values. Canceling returns focus to the book. An approved title persists after reconnecting with the original series position, reading progress and bookmarks. |
| In **My Reader → Collections → Manage collections**, create or select a collection and select books in List or Grid. Preview, cancel, then preview and save. | The preview names each book being added or removed. Canceling keeps the original membership. Reopening the saved collection shows the selected books with their own titles. |
| Open **Suggestions → Author collection suggestions** for a partially filled author shelf, inspect both sets of covers and approve the missing books. | Only the missing memberships are added. A competing author or series edit invalidates the review. The complete shelf disappears from suggestions after reopening. Titles, series numbers, percentages and bookmarks match the values immediately before approval. |
| Read further, reconnect and choose **Review undo**. | The review lists only the previous membership changes. After saving, the later reading position and any separately added books are still present. |
| Choose a book under **Review authors** and inspect its evidence. | The current converter credit, source information and proposed author are visible. A typed correction requires a new preview. Saving updates the selected book’s author. |
| Save a chapter’s author, reopen My Reader and choose **Preview matching chapters** on a sibling. | A matching printed title and consistent credits support the preview. **Review individually** lists conflicting creators, one-shots and unconfirmed titles. Saving updates only the reviewed author fields in one backed-up transaction. |
| On Windows, choose **Eject reader** after work finishes. | The control is unavailable during a transfer. A Windows refusal leaves the reader connected and offers a retry. After **Safe to unplug**, disconnect and check the collection under **My Books → Collections** and series order under **My Books → Series**. |
