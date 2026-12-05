# Accounts and orgs

The profile menu (your picture in the top bar) and Settings › Accounts list your accounts the way
Teams' own "Accounts and orgs" list does: one entry for each account in each organization.

```
Accounts and orgs
[briefcase] Example Org (Guest)        pat@example.invalid      <- personal account, guest in Example Org
[PE]        Pat Example                pat@example.invalid      <- personal account (Teams free)
[briefcase] Example Org             ✓  sam@example.invalid      <- work account at home (active)
+ Add account
```

## What the list holds

- A **work account** gives one entry for its home organization and one for each organization it
  is a guest of ("(Guest)" after the name). Until IronTeams has read the account's organizations
  once, it shows one entry with the account's name.
- A **personal Microsoft account** (Teams free, see [personal.md](personal.md)) gives its own
  entry (the person's picture or initials, the name, "Teams free") and one entry for each work
  organization that invited it as a guest.
- Under each entry is the account's email. Long names wrap to two lines; the email is cut short
  with "…".
- The entry this window runs has a check mark. Others show the unread chats the other-accounts
  listener knows (or the count the account had when it last ran).
- **Add account** at the bottom opens the chooser in Settings › Accounts (work or school, or
  personal), with the real sign-in; nothing to type.

Entries are grouped by account in the order the accounts were added; inside an account the home
(or personal) entry comes first, then the guest organizations by name. Settings › Accounts shows
the same entries under a heading per account (name, email), so the two views always agree
(`backend::settings::entry_rows` builds both).

The organizations of each account are saved in `config.json` (`accounts[].orgs`) whenever
IronTeams reads them from Teams (Settings, the profile menu), so other windows and the next start
list them too. A guest invitation that was not accepted yet is not listed.

## Picking an entry

- Another organization of the same account: IronTeams restarts in that organization
  (`--account label@tenant`).
- Another account: IronTeams restarts on that account, in the organization picked.
- First the switch asks when a call or unsent messages would be cut short, as before.
- An account that is open in another IronTeams window (below) is not switched to: its window comes
  to the front.
- A switch that fails shows its reason under the list (Settings) and in the menu.

## Several accounts open at once ("Open in new window")

Each entry of another account has an **Open in new window** button (the arrow icon in the menu, a
button in Settings). It starts a second IronTeams process for that account, next to this one:

- The command is the same program a restart uses (the AppImage file, the `.app` bundle with
  `open -n`, or the executable), with `--account <label>[@<tenant>] --window`.
- One window per account and organization: each has its own lock, `instances/<label>/instance.lock`
  (`instances/<label>@<tenant>/instance.lock` for an organization the account is a guest of) in the
  data folder, so a personal account and the same account as a guest of an organization are two
  windows. Starting a window that is already open brings it to the front (the instance socket's
  `activate`), also from the command line.
- The window runs its account without making it the active account in `config.json`: the main
  window keeps its account, and a plain start of IronTeams still opens the main window's account.
  Every write to `config.json` is done under a lock file (`config.lock`) shared by all windows.
- Entries of an account open in another window say "Open in another window"; a click brings that
  window forward.
- Each window has its own cache, keyring entry and engine. The other-accounts listener of one
  window does not poll an account that is open in its own window (that window notifies for it), so
  a message never shows twice.
- When more than one account is signed in, the window title, the Linux tray entry and the
  notifications name the account's organization (or the person's name for Teams free):
  "IronTeams — Example Org", "Sara · Example Org". A window of an organization the account is a
  guest of says so in the title: "IronTeams — Example Org (Guest)".

Known limits: each window has its own tray icon. The log folder is shared (lines of both
processes go to the same log files). The Windows and macOS tray tooltip does not name the account
yet. Updates are applied by whichever window quits for "Restart to update".

## A personal account as a guest in an organization

Microsoft lets a personal Microsoft account join a work organization as a guest (its refusal at
the work sign-in, AADSTS500200, says "unless explicitly invited to an organization"). IronTeams
models it like this:

- The account stays one `personal` account. Its `orgs` hold only the organizations it is a guest
  of; its own tenant (`consumers`, the Microsoft account tenant id
  `9188040d-6c67-4c5b-b112-36a304b66dad`) is never an organization and nothing is its "home".
- Picking one of those organizations sets the account's tenant to that organization's id. The
  account then runs as a work session of that tenant: the work client
  (`1fec8e78-bce4-4aaf-ab1b-5451cc387264`), the authority `login.microsoftonline.com/<tenant id>`
  and the device code (or the browser sign-in), the work Teams services, all of the app bar. Its
  refresh token is its own keyring entry (`<label>@<tenant id>`), its chats its own cache
  (`cache-<label>-<tenant id>.sqlite`). The personal token is never used there (it belongs to the
  Teams free client and cannot be redeemed by the work client), so the first visit signs in once.
- Its own entry switches it back to `consumers` and the Teams free session.
- Removing the account deletes the personal entry and every guest entry from the keyring.

### How the guest organizations are found — UNVERIFIED

- While the personal account runs in Teams free, IronTeams asks the Teams free middle tier for the
  account's tenants: `GET https://teams.live.com/api/mt/beta/users/tenants` with the Teams free
  middle-tier token (the work client lists tenants at `<middle tier>/beta/users/tenants`). This
  request has **not** been seen in a live Teams free session; if it is refused or answers
  something else, the list stays as it was and no guest entry shows (the account keeps its one
  personal entry). Nothing breaks.
- While it runs in a guest organization (work session), the work middle tier lists its tenants
  as for any guest; that list is saved too (the Microsoft account tenant is dropped).
- That the work device code accepts a personal Microsoft account at a guest tenant's authority
  with the work client is also UNVERIFIED live.

## Live check

1. With a work account and a personal account signed in, open the profile menu: each account in
   each organization shows once, the active one with a check mark, emails under the names.
2. Pick a guest organization of the work account: IronTeams restarts there; the menu marks it.
3. Pick the personal account's own entry: IronTeams restarts in Teams free.
4. If the personal account is a guest in an organization: does an entry for it appear after the
   profile menu was opened once in Teams free? Record the answer of `users/tenants` from the log
   (`tenants` request line, status). Pick it: the sign-in for that organization, then its chats.
5. "Open in new window" on the other account: a second window opens on it, titled with its
   organization; the first window keeps its account. Start IronTeams again from the desktop: the
   first window comes forward. Click the other account in the first window's menu: the second
   window comes forward.
6. Send a message to the account of the second window: one notification, from that window.

Record the date and the result of each step here.

## Results

Not run yet.

Docs synced to commit 7ecd71fe ("fix(ironteams): end the account borrow before switching to the personal account", 2026-12-03) plus the accounts-and-orgs change of `feat/accounts-and-orgs`.
