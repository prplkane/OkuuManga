# Using OkuuManga

OkuuManga has four tabs. **Library** holds the books on this computer, **Discover** downloads chapters, **My Reader** manages a connected e-reader and **Settings** selects the reader model and conversion options.

## Library

### Import books

In **Books on this computer**, use the archive button for one book or **Import multiple files…** or **Import folder…** for a batch. The batch review identifies new files, exact copies and files that need repair. After repairing a file, choose **Review again**. Search by title, series, filename or author. **Series grid** shows the series covers and their volumes. **List** shows the source files. Choose **Edit** to focus the selected source in **Book details**. Select volume checkboxes to convert a batch. **Retry failed volumes** keeps the successful exports.

Use **Import folder as one book…** to keep nested chapter folders together. A folder with loose pages such as a cover and chapter subfolders is also treated as one book by **Import folder…** when it contains no archives. The equivalent command is `okuu scan-folder <folder> --as-book`.

If an archive moved, select it in a batch review. **Reconnect** attaches an exact copy to the missing book and keeps its credits and volume assignment. If the bytes changed after review, review the file again.

### Titles and credits

Choose **Edit** on a Library chapter to review its export title and creators. A single numbered chapter is labeled **Chapter 1**, for example. A chapter batch lists the numbers it actually contains. **Chapter authors (one per line)** shows credits from the source or from a series match you confirmed. If a creator is credited only on the cover, enter their name and choose **Save volume settings**. Clearing the field and saving restores the source or confirmed credits. Convert again to include the change in the KEPUB that My Reader uses for author collections.

The series name and reading direction apply to every chapter in that series. Converting through any chapter or **Convert selected volumes** saves the shared settings and reviewed chapter edits together for that volume.

Confirming a MangaDex match requests volume boundaries for the selected series ID and chapter language. Library keeps the result for offline use. Locked assignments take priority. If there is no matching map, Library uses the volume information in the source or groups the chapters into batches.

Library keeps the acquisition history when Discover receives identical archive bytes through two sources. The packed volume includes those pages once. **Open book** opens the saved KEPUB for the selected reader and conversion settings. Reopening Library restores its page count. Library treats a source as unchanged while its size and modified time match the last full read, and reads every byte again when you convert. Choosing a different model or changing a credit updates which export is ready.

Before opening a KEPUB or reusing it for conversion or transfer, OkuuManga checks its size and SHA-256 digest. A damaged export or an older export without a digest needs a fresh conversion from the original sources. If the originals are offline, reconnect them before converting. A failed check leaves the reader copy in place.

### Replaced archives

If an imported archive is replaced at the same path by a file with different pages, Library marks it **Archive replaced — choose how to keep it**. Library doesn't convert it, and Kobo sync doesn't prepare a transfer until you choose.

- **Update this book** keeps the book's title, series, volume and place on each reader, and builds it from the new pages. Credits come from the new archive unless you entered your own. The next sync replaces the copy on the reader.
- **Import as separate book** leaves the previous book as it was converted, including any copy on a reader, and adds the archive as a new book. If its details match the previous book, it goes to the series' next volume number.

A replaced chapter pauses conversion for its entire volume, including batch retries. Choose **Review replaced archive** in the series grid to reach the choices. If the new archive matches a different chapter already in Library, **Update this book** identifies that chapter and stops. The separate-book choice reuses the existing copy.

Edited pages in an imported folder still update that folder's book. From the command line, run `okuu replaced-archive <archive> --update` or `--separate`. `okuu scan-folder` skips a replaced archive until you choose.

### Command-line conversion

`okuu convert` keeps the full name of an input folder, including dots. For example, `Sky Ch. 01` produces `Sky Ch. 01.kepub.epub`. The reading direction comes from ComicInfo when available and otherwise defaults to right-to-left. Use `--ltr` or `--rtl` to override it.

The converter refuses to overwrite the input archive or write inside an input folder. It writes the KEPUB beside the destination and moves it into place when it's complete, so a stopped conversion leaves any earlier export intact.

### Preview a conversion

Select a book, then choose **Preview conversion** directly below the list or grid. The preview names the source file and compares a source page with the selected reader’s output. On wide windows, **Book details** sits alongside the list and preview. Use the arrows to inspect both sides of a spread and every slice of a long strip. Crop, page contrast, spreads and strip slicing use the same settings for preview, export and Kobo sync.

## Discover

### MangaDex series

In **Discover**, search a MangaDex title or paste its series link. Open the series, choose a language and select a release for each chapter. **Download missing** skips editions already in the queue, Library or the recorded reader inventory. An independently imported chapter with an unconfirmed edition appears as a possible match. **Save series** keeps the language and **Check for new chapters** refreshes the saved feed. The release label identifies the translation group or uploader. The book keeps the credited series creators.

For an older MangaDex download, or a release that originally listed no creators, choose **Look up chapter credits** in Discover. The app checks the original release, fills in the Library credit and opens the existing chapter. Choose **Convert** to write the corrected title and creators into a KEPUB. A saved author edit still takes precedence.

### Single chapters, OPDS and direct links

Under **Add a chapter**, **MangaDex** accepts a chapter link or ID. **Suwayomi / OPDS** browses an OPDS 1 Atom catalog and follows its CBZ or ZIP acquisition links. **CBZ archive** accepts a direct book download URL. All three use the same resumable queue. **Open in Library** takes you to the downloaded chapter for editing, preview and conversion.

Discover checks the archive and decodes each page before marking a download complete. If a page is unreadable, retry the failed job after the provider repairs the archive.

If a direct CBZ link expires, choose **Replace expired link** on its Discover download. Paste the publisher’s fresh link. The same job verifies the replacement from byte zero and keeps any provider retry time.

### Komga and Kavita catalogs

In **Discover → Saved catalogs → Add catalog**, enter a name and choose **Komga** or **Kavita**. For Komga, enter the server address or its OPDS 1.2 URL and the server's API key. For Kavita, paste your personal OPDS URL, or enter the server address and your Auth Key separately. Open a saved name after restarting, browse to a chapter and choose **Download → Open in Library**. Use **Edit** to rename the connection, replace its key or remove it. Downloaded books remain in Library. Keys are stored in the operating system's credential store. Saved catalogs follow links on their configured server.

## My Reader

### Name a reader and send books

Choose **Rename reader** next to the connected reader to give it a name on this computer. My Reader remembers the name across reconnects, and Discover uses it when showing the last reader's inventory. To restore the model name, clear the field and save.

In **My Reader → Send from Library**, check the covers and titles you want to send. The selected-title list updates as you choose. **Preview sync** shows the copies and removals for this reader. Changing a selection clears that preview. **Apply reviewed sync** carries out the listed changes. Hover over a transfer action, focus it with Tab, or open its **?** button for an explanation. Escape closes the hint.

**Previously sent from this Library** shows the copies tracked for that reader. **In reader library** means the Kobo indexed the book. The percentage is how much you have read. Selecting an already-sent volume checks for an update. An unchanged copy produces an empty transfer preview. **Repair indexed metadata** backs up the Kobo database before correcting the titles, series and series numbers of previously sent books.

While **Checking file…** appears, you can browse the catalog and select volumes. Discover counts a book as present only after it matches a verified transfer. My Reader reuses a previous check for the same reader, path, file size and timestamps. Changes that preserve all of those details may only become visible on a full check. Sync reads the file again before replacing or removing it.

### Browse and edit books

Open **My Reader → Series** to see the series saved on your reader. Each card shows covers and a book count. Open a series to browse its books in series-number order. **No series** holds books without a saved series. On Kobo, **Collections** shows your saved collections and their members. **All books** opens the full catalog with search, a series filter and a reading-status filter when progress is available.

My Reader starts in **Series** when it finds a saved series and in **All books** otherwise. It remembers your last browsing view and your **Grid** or **List** choice. Grid shows up to 72 items per page and List shows 20. Covers are cached on this computer. Choose **Refresh readers** after replacing a book file to see its new cover.

Choose **Edit** on a book to open its title, series name and series number beside the selected card. **Preview changes** shows the old and proposed values in the same place. **Back to editing** keeps your draft. **Escape** or **Cancel edit** returns to the book. **Apply on Kobo** backs up the catalog and writes the approved metadata. On a mounted folder reader, **Save in OkuuManga** keeps the edit on this computer.

### Series suggestions

The **Suggestions** row above the shelves brings together series, author collections and author credits. Initial series suggestions use catalog titles, series, folder and chapter or volume numbers. For uncertain EPUB, KEPUB and CBZ books, open **Suggestions → Organization suggestions → Check opening pages**. The app reads embedded metadata and up to three opening pages locally. Windows can also read text from images using an installed OCR language. **Review group** shows the source of a page-assisted match and the proposed edits. Approving a group saves its edits and refreshes the shelves.

### Author collections

To create an author shelf manually, open **Collections → Manage collections**, choose **New collection**, enter the author's name and select the books by cover or title. **Preview membership** lists each addition and removal. **Save collection** makes it visible in **My Books → Collections** on the Kobo. The books keep their individual titles, series positions and reading progress. **Review undo** lets you reverse the last membership edit after reconnecting, even if you have read further or added other books in the meantime. Undoing the additions to a new collection leaves the named collection in place.

Open **Suggestions → Author collection suggestions** to find two or more standalone books with the same saved author. A blank series field makes a book eligible even if it has a saved number. **Missing from collection** and **Already collected** show the matching titles and covers in List or Grid. Select **Review additions**, then **Approve additions** to create the author’s collection or add the missing books to an existing one. A completed collection drops out of the suggestions. **Collections → Manage collections → Review undo** can reverse the additions.

### Author credits

If **Review authors** appears, choose a book and select **Inspect author evidence**. For a catalog credit such as KCC, the app shows available creator metadata, printed bylines and folder clues. Conflicting credits require you to enter a name and preview it. **Save reviewed author** updates the chosen book's author in the Kobo catalog.

On a numbered chapter, **Preview matching chapters** checks other converter credits in the same series and folder against their opening pages. Review the proposed books and expand **Review individually** to see exceptions. One-shots, conflicting creators, unconfirmed titles and volumes with uncertain credits stay available for individual review. **Save reviewed credits** saves the listed changes together with a catalog backup. The original book files retain their embedded metadata.

### Eject

On Windows, choose **Eject reader** when the removable reader is idle. Unplug when **Safe to unplug** appears. If Windows is still using the volume, close the open files and retry.

On macOS, wait for the transfer to finish. In Finder, click the eject icon next to the reader under **Locations**. Unplug once the reader disappears from the sidebar.

## Settings and feedback

**Settings → About OkuuManga** shows the installed version. Choose **Report a problem** to open GitHub in your browser. Use **Bug report** for an unexpected result, or **Reader feedback** to share what worked or where you got stuck. [GitHub issue forms](https://github.com/prplkane/OkuuManga/issues/new/choose)
