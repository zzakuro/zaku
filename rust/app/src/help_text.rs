//! Byte-identical `--help` text for each subcommand, as printed at 80 columns.
//!
//! Generated from the Python original with `HOME=rec-home` and `COLUMNS=80`.
//! `{ROOT}` stands for the runtime default download root (`~/zakuro-depots`);
//! `render` substitutes it and wraps the line the way argparse does.

pub const TOP: &str = r####"usage: zaku [-h] [--version] [--config CONFIG] COMMAND ...

Download Steam depot contents by app id or manifest.

positional arguments:
  COMMAND
    info           show depots and manifests
    search         find an app id from a game name
    probe          work out which app a folder is
    owned          list installed apps
    harvest        dump installed manifests as JSON
    licenses       what the logged-in account holds
    depots         fetch specific depot manifests (DepotDownloader)
    app            fetch what the licence points at (SteamCMD)
    verify         re-check a downloaded depot
    batch          run a list of apps through the queue
    describe       read a .lua or .manifest and print its plan
    luatools       download a LuaTools package (a .zip, a folder, a .lua or a
                   .manifest), one process per depot
    get            app id -> depot contents on disk
    getraw         explicit depot:manifest pairs -> contents on disk, no lua
                   or package needed
    plan           print what `get` would do, and stop
    auto           download, patch and fix, in that order, for one app
    provider       list manifest sources and their state
    entitlement    the entitlement component: install, report, remove
    fixes          what fixes exist for a title or a tag (read-only, needs no
                   account)
    auth           the credentials the fix sources need: status, store one,
                   remove one
    fixapply       drop a fix's files into a game directory. One-way, and
                   recorded
    onlinefix      install a prebuilt online fix from online-fix.me: search,
                   download, unpack, and put it in a game folder
    csrin          browse cs.rin.ru: search threads, read one, and queue its
                   attachments and mirrors
    download       fetch URLs with aria2, Surge or the built-in engine: a
                   queue, resumed, one failure never stopping the rest
    tools          install or report on tools
    library        what this machine has fetched
    config         where this tool reads its settings from
    upload         send a file to one or more public file hosts
    archive        pack a patched game folder into an archive
    web            serve the browser interface on loopback
    tui            the same front end in a terminal, with no browser
    scan           report what a game needs, and change nothing
    fix            act on what `zaku prep` detected, or undo it
    crack          package a patched game as a zip: the patch, not the 3.65 GB
    autopatch      put gbe_fork in a game and say whether it worked. `zaku
                   fix` is the one that unpacks SteamStub, loads the client
                   through a proxy, or undoes

options:
  -h, --help       show this help message and exit
  --version        show program's version number and exit
  --config CONFIG  JSON file of defaults. Searched for when not given:
                   ZAKURO_CONFIG, then the platform config home (see `zaku
                   config`), then ./config.json. Command-line flags always
                   win.

Downloads only what the logged-in account is entitled to. Credentials come
from --steam-user/--steam-pass, ZC_STEAM_USER/ZC_STEAM_PASS, or
~/.steam/credentials -- never from the config file.
"####;

pub const SUBCOMMANDS: &[(&str, &str)] = &[
    (
        "app",
        r####"usage: zaku app [-h] [--folder FOLDER] [--branch BRANCH] [--out OUT]
                [--include-shared] [--validate] [--dry-run]
                [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                [--steam-home STEAM_HOME] [--json] [--quiet]
                [--max-running MAX_RUNNING]
                [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --folder FOLDER       a directory the game is installed in; proved from
                        rather than searched for
  --branch BRANCH       branch to fetch (default: public)
  --out OUT             where downloads go (default: {ROOT})
  --include-shared      also fetch shared config depots (ids under 1000),
                        which are not needed to run the game
  --validate            re-check every file against its manifest (slow)
  --dry-run             work out the plan and stop
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
"####,
    ),
    (
        "archive",
        r####"usage: zaku archive [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                    [--zip PATH] [--format {,7z,rar}] [--add PATH] [--tag TAG]
                    [--tools] [--upload HOSTS] [--upload-token TOKEN]
                    [--dry-run]
                    [game ...]

positional arguments:
  game                  one or more game directories that have been patched

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --zip PATH            where to write the archive (default: `<Game Name>
                        [ZAKURO].<ext>` beside the game)
  --format {,7z,rar}    which archiver to use. A filter, not a hint: asking
                        for one that is not installed is refused rather than
                        silently using the other. Default: 7-Zip, then WinRAR
  --add PATH            a file or folder to copy into the game folder before
                        packing, so it travels inside the archive. Repeat it,
                        up to 5 times. The copies stay in the folder
                        afterwards, so a second run is a no-op.
  --tag TAG             the tag on the default name, replacing the [ZAKURO] in
                        `<Game Name> [ZAKURO].<ext>`. Ignored when --zip names
                        the output.
  --tools               list the archivers and whether they are installed
  --upload HOSTS        send the archive once it is packed: a comma-separated
                        list, or `all` for every host. Same uploader as `zaku
                        upload`, so the same limits and refusals
  --upload-token TOKEN  login token for the upload; $ZAKU_UPLOAD_TOKEN
                        otherwise
  --dry-run             say what would be packed and where, and stop
"####,
    ),
    (
        "auth",
        r####"usage: zaku auth [-h] [--cookie VALUE] [--key KEY] [--code CODE]
                 [--token TOKEN] [--service NAME] [--json]
                 [{status,ryuu,luatools,csrin,logout}]

positional arguments:
  {status,ryuu,luatools,csrin,logout}

options:
  -h, --help            show this help message and exit
  --cookie VALUE        the session cookie to store, for `zaku auth ryuu`.
                        Never echoed back
  --key KEY             an API key to store, for `zaku auth ryuu --key`. Sent
                        as X-Auth-Key for a fix archive; the cookie is the
                        credential proven to work there. Never echoed back
  --code CODE           the 6-character code `/login` gives you, for `zaku
                        auth luatools`. Single-use and valid for five minutes;
                        exchanging it stores a session that renews itself.
                        Never echoed back
  --token TOKEN         a lua.tools access token you already have, for `zaku
                        auth luatools --token`. Stored beside the session and
                        used until the service refuses it -- it carries no
                        refresh token, which is the difference between this
                        and `--code`. Never echoed back
  --service NAME        with `logout`, remove only this service's credential.
                        Omitted removes every stored credential, including the
                        upload token, which no service name covers
  --json
"####,
    ),
    (
        "auto",
        r####"usage: zaku auto [-h] [--manifest-source {mirror,archive,cdn,auto}]
                 [--provider PROVIDER] [--out OUT] [--allow-in-steam-library]
                 [--os {windows,linux,macos}] [--branch BRANCH]
                 [--emit {files,library}] [--only ONLY] [--exclude EXCLUDE]
                 [--include-language] [--depotkey HEX] [--keys-file PATH]
                 [--allow-suspect-key] [--no-config-vdf] [--no-keydb]
                 [--no-manifesthub] [--entitlement {auto,on,off}] [--app-info]
                 [--steam-root STEAM_ROOT] [--library LIBRARY]
                 [--connections CONNECTIONS] [--depotdownloader PATH]
                 [--max-threads N] [--username USERNAME] [--password PASSWORD]
                 [--log-run] [--no-validate] [--keep-going] [--dry-run]
                 [--json] [--quiet] [--cellid CELLID] [--lancache]
                 [--max-downloads N] [--api-emulator] [--steamless]
                 [--game-fixes]
                 [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --manifest-source {mirror,archive,cdn,auto}
                        where to fetch a manifest the package does not carry:
                        'mirror' (one HTTPS GET, no fallback), 'archive' (the
                        Internet Archive's snapshot of ManifestHub -- a second
                        host with no key, keyed by app id), 'cdn' (a request
                        code from a third-party service, then the manifest
                        from Valve's own content host), or 'auto' (the default
                        -- the mirror, then the archive, then the content
                        host, and each later one only when the one before it
                        said it did not have that build rather than that it
                        could not answer)
  --provider PROVIDER   ryuu, hubcap, local, or a path to a package directory
                        / .zip / .lua (default: the first configured of ryuu
                        then hubcap)
  --out OUT             where downloads go (default: {ROOT})
  --allow-in-steam-library
                        allow --out inside a directory that has a steamapps/.
                        Nothing is ever written inside steamapps/ -- a
                        download lands in <out>/<installdir> -- but Steam and
                        the disk will disagree about what the library
                        contains, so this is opt-in
  --os {windows,linux,macos}
                        which platform's content to fetch (default: windows,
                        so a Linux host can fetch Windows builds)
  --branch BRANCH       branch to fetch (default: public)
  --emit {files,library}
                        files: depot contents only. library: also write an
                        appmanifest and register it in a Steam library
                        (default: files)
  --only ONLY           comma-separated depot ids to fetch
  --exclude EXCLUDE     comma-separated depot ids to skip
  --include-language    also fetch language depots
  --depotkey HEX        a 64-hex depot key, for a package whose lua carries
                        none
  --keys-file PATH      a key.vdf of 'depot;key' lines
  --allow-suspect-key   use a key from the community database even though it
                        cannot be told apart from a content hash
  --no-config-vdf       do not read depot keys from Steam's config.vdf
  --no-keydb            do not read the community key database
  --no-manifesthub      do not cross-check community keys against ManifestHub.
                        By default a pool key that ManifestHub also publishes
                        is usable without --allow-suspect-key; a disagreement
                        keeps the pool value and stays suspect
  --entitlement {auto,on,off}
                        consult the Steam install for a depot key this package
                        does not carry. off (the default): never. auto: use
                        the component if it is already installed. on: install
                        it first, which writes a lua into the Steam install
  --app-info            ask Steam for the app's depot metadata. Buys depot
                        names and oslist, which platform filtering otherwise
                        has to guess at, at the cost of a round trip and a
                        working steamcmd
  --steam-root STEAM_ROOT
                        the Steam install to write the lua into
  --library LIBRARY     a Steam library root for --emit library
  --connections CONNECTIONS
                        concurrent chunk downloads per depot. This and --max-
                        threads are the same knob: both reach
                        DepotDownloaderMod's -max-downloads, and --max-threads
                        wins if both are given. Omit both to leave the tool's
                        own default alone
  --depotdownloader PATH
                        a DepotDownloaderMod executable, for a second install
                        or a build this did not download. One process is
                        started per depot: its -manifestfile takes a single
                        manifest, so depots cannot be batched into one process
  --max-threads N       DepotDownloaderMod's own thread count; 0 leaves its
                        default alone
  --username USERNAME   Steam account to authenticate with. Omit to use the
                        credentials already on this machine
  --password PASSWORD   Steam password. Prefer ZC_STEAM_PASS or
                        ~/.steam/credentials: a flag is visible to every
                        process on the box
  --log-run             append one JSONL line per depot to
                        <out>/.zaku/logs/<appid>-<time>.jsonl. Records which
                        depots and builds were fetched; never records key
                        values
  --no-validate         trust a file of the right size without re-hashing it.
                        Faster on a resume, and wrong on a partial one: depot
                        files are preallocated, so size proves nothing
  --keep-going          carry on with the next depot after one fails
  --dry-run             print the plan and stop
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
  --api-emulator        with the download: deploy gbe_fork for the Steamworks
                        API
  --steamless           with the download: remove SteamStub packing with
                        Steamless
  --game-fixes          after the patch, apply this title's published fix if
                        it has one. Needs a Ryuu credential, and is a note
                        rather than a failure when one is not stored
"####,
    ),
    (
        "autopatch",
        r####"usage: zaku autopatch [-h] [--appid N] [--patcher WHO] [--zakuro-dir DIR]
                      [--backend {,rune}]
                      [--rune-profile {,regular,steakclient,steamclient}]
                      [--rune-drm {,steamless,steamstub}]
                      [--rune-mode {,crack,crackonly,both}]
                      [--force-interfaces] [--restore] [--force]
                      [--max-running N] [--dry-run] [--to-zip ZIP] [--quiet]
                      [--json]
                      [game ...]

positional arguments:
  game                  one or more game directories

options:
  -h, --help            show this help message and exit
  --appid N             the Steam app id, for a game that ships no
                        steam_appid.txt of its own
  --patcher WHO         who swaps the DLL. `zaku` is this tool; `zakuro-tool`
                        delegates the deploy to zakuro-tool and then repairs
                        what it leaves -- it alone produces a game that does
                        not start, because it copies the emulator's whole
                        steam_settings template and writes it at the game root
                        only. Default zaku
  --zakuro-dir DIR      where zakuro-tool is; else $ZAKURO_TOOL, then the
                        usual documents folders, then PATH
  --force-interfaces    always write steam_settings/steam_interfaces.txt, even
                        where the game's steam_api.dll is new enough for the
                        emulator's own defaults
  --restore             undo, from the journal
  --force               patch even though another patcher's work is here
  --max-running N       games at a time (default 2)
  --dry-run             say what would be written, and stop
  --to-zip ZIP          write a crack for this game WITHOUT touching it: the
                        Steamworks DLLs, the executables and the app id are
                        copied to a scratch directory, the copy is patched,
                        the copy is zipped and the copy is deleted. For a game
                        you are not allowed to write to. From RUNEAutoCracker,
                        which has this mode and `zaku crack` did not
  --quiet               print the outcome only, not the per-file narration
  --json                machine-readable on stdout; everything else on stderr

RUNE:
  which RUNE profile to deploy. Needs --patcher zakuro-tool --backend rune.
  The payload is the vendored, hash-pinned copy; nothing is fetched

  --backend {,rune}     `rune` deploys RUNE from the vendored payload instead
                        of gbe_fork
  --rune-profile {,regular,steakclient,steamclient}
                        RUNE's emulator profile (default: regular, which is
                        RUNE's name for the steam_api*.dll layout; steakclient
                        deploys winmm.dll and needs a 64-bit game; steamclient
                        patches SHELL32 in place)
  --rune-drm {,steamless,steamstub}
                        how to remove SteamStub (default: steamless, which is
                        a local pass over the file; steamstub deploys RUNE's
                        proxy patcher instead)
  --rune-mode {,crack,crackonly,both}
                        RUNE's own output mode (default: its setting, crack)
"####,
    ),
    (
        "batch",
        r####"usage: zaku batch [-h] [--folder FOLDER] [--branch BRANCH] [--out OUT]
                  [--include-shared] [--validate] [--dry-run]
                  [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                  [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                  [--steam-home STEAM_HOME] [--json] [--quiet]
                  [--max-running MAX_RUNNING] [--cellid CELLID] [--lancache]
                  [--max-downloads N] [--via {depots,app}]
                  [--max-threads MAX_THREADS] [--os OS] [--osarch OSARCH]
                  [--all-platforms] [--all-languages] [--all-archs]
                  [--manifest-only] [--verify-all]
                  [--branch-password BRANCH_PASSWORD]
                  [--beta-password BETA_PASSWORD] [--fix] [--api-emulator]
                  [--steamless] [--game-fixes] [--package-token PACKAGE_TOKEN]
                  [app] list

positional arguments:
  app                   an app id, or a game name to look up
  list                  a file of app ids or names, one per line, or - for
                        standard input

options:
  -h, --help            show this help message and exit
  --folder FOLDER       a directory the game is installed in; proved from
                        rather than searched for
  --branch BRANCH       branch to fetch (default: public)
  --out OUT             where downloads go (default: {ROOT})
  --include-shared      also fetch shared config depots (ids under 1000),
                        which are not needed to run the game
  --validate            re-check every file against its manifest (slow)
  --dry-run             work out the plan and stop
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
  --via {depots,app}    which driver to use: DepotDownloader by manifest
                        (default), or SteamCMD by licence
  --max-threads MAX_THREADS
                        parallel file fetches inside DepotDownloader, passed
                        as its -max-downloads
  --os OS               target OS (windows, linux, ...)
  --osarch OSARCH       target architecture
  --all-platforms       every platform depot. Prefer this or --os over naming
                        depot ids by hand
  --all-languages       every language depot, not just the default
  --all-archs           every architecture variant
  --manifest-only       write the manifest listings and no content -- the
                        archival listing of what a build contains
  --verify-all          verify every file, not only the depots named
  --branch-password BRANCH_PASSWORD
                        private branch password
  --beta-password BETA_PASSWORD
                        beta branch password
  --fix                 patch each game after it is downloaded: answer its
                        Steamworks API, and unpack it if it is SteamStub
                        packed. Needs --api-emulator or --steamless to change
                        anything; without either it is still detected and
                        reported
  --api-emulator        with --fix: deploy gbe_fork for the Steamworks API
  --steamless           with --fix: remove SteamStub packing with Steamless
  --game-fixes          after the patch, apply this title's published fix from
                        lua.tools if it has one. Off by default: a fix
                        overwrites the files the patch just wrote, which is
                        the point of a fix and also not something to do
                        unasked. Fetching one needs ZY_FIXES_TOKEN; asking
                        whether one exists needs nothing
  --package-token PACKAGE_TOKEN
                        package access token
"####,
    ),
    (
        "config",
        r####"usage: zaku config [-h] [--init] [--json]

options:
  -h, --help  show this help message and exit
  --init      write a commented starting point, refusing to overwrite an
              existing file
  --json      machine-readable on stdout; everything else on stderr
"####,
    ),
    (
        "crack",
        r####"usage: zaku crack [-h] [--zip PATH] [--dry-run] [--quiet] [--json] game

positional arguments:
  game        a game directory that `zaku fix` has patched

options:
  -h, --help  show this help message and exit
  --zip PATH  where to write the zip. Default: crack-<appid>.zip beside the
              game, outside it
  --dry-run   say what would go in it, and write nothing
  --quiet     print the outcome only, not the per-file narration
  --json      machine-readable on stdout; everything else on stderr
"####,
    ),
    (
        "csrin",
        r####"usage: zaku csrin [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                  [--forum ID] [--links] [--engine {aria2,surge,builtin,auto}]
                  [--connections CONNECTIONS] [--force] [--limit LIMIT]
                  [{search,latest,topic,get}] [target]

positional arguments:
  {search,latest,topic,get}
  target                a search term (search), a forum id (latest), or a
                        topic id or URL (topic, get)

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --forum ID            restrict a search, or list one forum: 22 is Steam
                        Content Sharing, 20 the Developer Forum. Needs a
                        session -- see `zaku auth csrin`
  --links               with `get`, queue the external mirrors in the thread
                        as well as the board's own attachments
  --engine {aria2,surge,builtin,auto}
                        which downloader drains the queue: aria2 and surge are
                        used if installed, otherwise the built-in one
  --connections CONNECTIONS
                        connections per file (default 4)
  --force               fetch files that are already on disk
  --limit LIMIT         how many threads to list (default 20)
"####,
    ),
    (
        "depots",
        r####"usage: zaku depots [-h] [--folder FOLDER] [--branch BRANCH] [--out OUT]
                   [--include-shared] [--validate] [--dry-run]
                   [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                   [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                   [--steam-home STEAM_HOME] [--json] [--quiet]
                   [--max-running MAX_RUNNING] [--cellid CELLID] [--lancache]
                   [--max-downloads N] [--depot DEPOT:MANIFEST]
                   [--manifest DEPOT:MANIFEST] [--filelist FILELIST]
                   [--language LANGUAGE] [--include-language]
                   [--depot-ids A,B,C] [--skip-depot A,B,C] [--source LUA]
                   [--max-threads MAX_THREADS] [--os OS] [--osarch OSARCH]
                   [--all-platforms] [--all-languages] [--all-archs]
                   [--manifest-only] [--verify-all]
                   [--branch-password BRANCH_PASSWORD]
                   [--beta-password BETA_PASSWORD]
                   [--package-token PACKAGE_TOKEN]
                   [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --folder FOLDER       a directory the game is installed in; proved from
                        rather than searched for
  --branch BRANCH       branch to fetch (default: public)
  --out OUT             where downloads go (default: {ROOT})
  --include-shared      also fetch shared config depots (ids under 1000),
                        which are not needed to run the game
  --validate            re-check every file against its manifest (slow)
  --dry-run             work out the plan and stop
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
  --depot DEPOT:MANIFEST
                        add one by hand; repeatable
  --manifest DEPOT:MANIFEST
                        override the manifest for a depot; repeatable
  --filelist FILELIST   only these files
  --language LANGUAGE   language, where supported
  --include-language    also fetch language depots. Off by default: a title
                        with a dozen languages is a dozen depots nobody asked
                        for, and DepotDownloaderMod warns against mixing them
                        with content under one --dir
  --depot-ids A,B,C     fetch only these depot ids, so a content depot can be
                        picked without reading anyone's website
  --skip-depot A,B,C    skip these depot ids
  --source LUA          take the plan from a LuaTools .lua instead of from
                        live app info, and use the .manifest file and depot
                        keys beside it when they are there
  --max-threads MAX_THREADS
                        parallel file fetches inside DepotDownloader, passed
                        as its -max-downloads
  --os OS               target OS (windows, linux, ...)
  --osarch OSARCH       target architecture
  --all-platforms       every platform depot. Prefer this or --os over naming
                        depot ids by hand
  --all-languages       every language depot, not just the default
  --all-archs           every architecture variant
  --manifest-only       write the manifest listings and no content -- the
                        archival listing of what a build contains
  --verify-all          verify every file, not only the depots named
  --branch-password BRANCH_PASSWORD
                        private branch password
  --beta-password BETA_PASSWORD
                        beta branch password
  --package-token PACKAGE_TOKEN
                        package access token
"####,
    ),
    (
        "describe",
        r####"usage: zaku describe [-h] [--json] [--quiet] [--max-running MAX_RUNNING] file

positional arguments:
  file

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
"####,
    ),
    (
        "download",
        r####"usage: zaku download [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                     [--engine {aria2,surge,builtin,auto}]
                     [--connections CONNECTIONS] [--name FILE] [--force]
                     URL [URL ...]

positional arguments:
  URL

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --engine {aria2,surge,builtin,auto}
  --connections CONNECTIONS
  --name FILE           the output filename, for a single URL
  --force               fetch even when the destination already has bytes
"####,
    ),
    (
        "entitlement",
        r####"usage: zaku entitlement [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                        [--force] [--steam-root STEAM_ROOT]
                        [{status,install,remove}]

positional arguments:
  {status,install,remove}

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --force               replace an existing install
  --steam-root STEAM_ROOT
                        the Steam install to act on
"####,
    ),
    (
        "fix",
        r####"usage: zaku fix [-h] [--list LIST] [--all-under DIR]
                [--max-running MAX_RUNNING] [--no-emulator] [--no-steamless]
                [--drm METHOD] [--force-interfaces] [--restore] [--dry-run]
                [--allow-in-steam-library] [--gbe-dir PATH]
                [--engine-dir PATH] [--appid N] [--zakuro-dir PATH] [--force]
                [--quiet] [--json]
                [game ...]

positional arguments:
  game                  one or more game directories

options:
  -h, --help            show this help message and exit
  --list LIST           a file of game directories, one per line, or - for
                        standard input
  --all-under DIR       every directory under DIR that holds an executable
                        directly
  --max-running MAX_RUNNING
                        games to work on at once (default: 2)
  --no-emulator, --no-api-emulator
                        do NOT deploy gbe_fork, even if there is a Steamworks
                        API here to answer. Everything else still happens
  --no-steamless        do NOT run Steamless, even if an executable is
                        SteamStub-packed. Everything else still happens
  --drm METHOD          how to remove SteamStub. `steamless` (default)
                        rewrites the executable and keeps a backup to undo it;
                        `steamstub` deploys a proxy winmm.dll from the
                        vendored RUNE payload and leaves the executable byte-
                        identical, so nothing needs backing up. Ignored with
                        --no-steamless
  --force-interfaces    always write steam_settings/steam_interfaces.txt, even
                        where the game's steam_api.dll is new enough for the
                        emulator's own defaults. For a current game that still
                        will not start
  --restore             undo a previous fix, using its journal
  --dry-run             say what would be done and stop
  --allow-in-steam-library
                        patch a game even though it sits inside a Steam
                        library, instead of copying it out first
  --gbe-dir PATH        where gbe_fork lives (default: vendor/gbe_fork, or
                        $ZAKU_GBE_DIR)
  --engine-dir PATH     where Steamless lives (default: vendor/steamless, or
                        $ZAKU_STEAMLESS_DIR)
  --appid N             the Steam app id, for a game whose install ships no
                        steam_appid.txt. Without it the emulator runs as appid
                        0, so achievements, cloud and DLC do not work. Ignored
                        when the game declares one, which always wins
  --zakuro-dir PATH     where zakuro-tool is installed, so a patch it made
                        here is recognised before this one adds a second
                        emulator to the same directory (default: $ZAKURO_DIR,
                        or $ZAKURO_MARKER_DIR for its receipts alone). Its
                        default receipt lives inside its own tree, so without
                        this only the in-game fingerprints are checked
  --force               patch even though another patcher has already been
                        here. Two emulators in one process is the one outcome
                        both tools forbid -- whichever loads second loses --
                        so this is an override of a refusal, not a preference
  --quiet               print the outcome only, not the per-stage narration
  --json                print the outcome as JSON on stdout; everything else
                        stays on stderr
"####,
    ),
    (
        "fixapply",
        r####"usage: zaku fixapply [-h] [--from ZIP] [--fix-id ID] [--title TEXT]
                     [--appid N] [--dry-run] [--force] [--for-lua LUA]
                     [--quiet] [--json]
                     game

positional arguments:
  game           a game directory the fix applies to

options:
  -h, --help     show this help message and exit
  --from ZIP     the fix archive to apply. Required -- a fix is applied from a
                 file you have, so this works with no account
  --fix-id ID    which fix this is, for the record under .zaku-fixes/.
                 Whatever `zaku fixes <appid>` printed
  --title TEXT   the fix's build id, kept in the record for display
  --appid N
  --dry-run      say what would be written, and stop
  --force        apply even though this fix supplies its own Steam API and
                 `zaku fix` has already patched this game. The two together
                 leave two Steam API implementations in one process; the
                 refusal names the `zaku fix --restore` that resolves it
  --for-lua LUA  the fix's own lua, pinning the build it was made for. Refuses
                 to apply over a folder holding a different build. Omitted,
                 one beside the archive or in the game directory is used if
                 there is one
  --quiet
  --json
"####,
    ),
    (
        "fixes",
        r####"usage: zaku fixes [-h] [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                  [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                  [--steam-home STEAM_HOME] [--tag SLUG] [--search TEXT]
                  [--applied] [--os OS] [--all-platforms] [--ryuu]
                  [--ryuu-key KEY] [--ryuu-request KIND] [--ryuu-branch NAME]
                  [--hvauto] [--crakfiles] [--out DIR] [--slot NAME]
                  [--dry-run] [--json] [--quiet] [--steam-root STEAM_ROOT]
                  [--fetch] [--login] [--for-lua LUA] [--from ZIP]
                  [game]

positional arguments:
  game                  an app id or a game name; or, with --applied, a game
                        directory to read applied fixes out of

options:
  -h, --help            show this help message and exit
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --tag SLUG            every game carrying this tag slug, e.g. online-fix,
                        ubisoft, voices38-crack
  --search TEXT         substring of name or appid, across the whole catalogue
  --applied             read this game directory's fix records instead of
                        asking the service. Writes nothing and uses no network
  --os OS               with --fetch: keep only the depots whose name says
                        they hold content for this platform. A depot whose
                        name carries no platform word is kept
  --all-platforms       with --fetch: keep every platform's depots
  --ryuu                ask Ryuu instead of lua.tools, and download the fix it
                        has for this app id, from its public catalogue. The
                        catalogue needs no login; the archive does, so this
                        needs a session cookie (`zaku auth ryuu --cookie`) or
                        an API key (`ZY_RYUU_KEY`, `--ryuu-key`)
  --ryuu-key KEY        with --ryuu: an API key, sent as X-Auth-Key instead of
                        (or beside) the session cookie. Defaults to
                        `ZY_RYUU_KEY` in the environment, then a key stored
                        with `zaku auth ryuu --key`. Never printed
  --ryuu-request KIND   with --ryuu: ask Ryuu to generate instead of
                        downloading. 'update' asks for the fix of the build
                        Steam serves now, 'game' asks for a title it does not
                        list, 'branch' asks for a non-public branch (--ryuu-
                        branch). All three are rate limited and sent only when
                        asked for; --dry-run says which URL would go
  --ryuu-branch NAME    with --ryuu-request: the branch name, for 'branch'. A
                        branch is not a build id and not a platform tag
  --hvauto              ask KoriaPolis/HVAuto instead: a public JSON catalogue
                        keyed by build id, as a backup source. Readable with
                        no credential, and **not fetchable** -- 107 of its 108
                        links are on buzzheavier, behind a Cloudflare
                        interstitial. It lists them and says so
  --crakfiles           ask KoriaPolis/CrakFiles instead: a public JSON
                        catalogue keyed by build id, with the cs.rin.ru post
                        each fix came from. Fetches from pixeldrain and
                        verifies the host's sha256; 43 of its 48 archives are
                        rar/7z, which this tool names rather than opens
  --out DIR             where --ryuu/--hvauto/--crakfiles writes the archive
                        (default: this directory). Only used with those
  --slot NAME           with a fix source, only this slot: 'fix' or
                        'manifest'. Ryuu, HVAuto and CrakFiles publish
                        archives and no lua pinning a build, so only 'fix' is
                        fetchable and 'manifest' is refused with the reason
                        rather than quietly fetching the other one. With
                        --fetch it means 'fetch this one and stop': 'fix'
                        grabs the archive without downloading the build it was
                        made for, and 'manifest' grabs the lua alone
  --dry-run             with --ryuu/--hvauto/--crakfiles, say which archive
                        would be fetched and where; with --fetch, rehearse the
                        whole workflow -- which lua, which build, which zip --
                        and stop. Every other shape of this command writes
                        nothing already
  --json
  --quiet
  --steam-root STEAM_ROOT
                        the Steam install holding config/stplug-in/, if it is
                        not named by ZY_STEAM_ROOT
  --fetch               with a game: download the build this fix was made for,
                        then apply it, in that order. Takes the fix's lua from
                        --for-lua, from config/stplug-in/, or from the
                        service; and the zip from --from or the service
  --login               with --fetch, download as the logged-in account
                        instead of anonymously. For a depot whose manifest
                        file is not enough on its own -- which is an app
                        access token, not an entitlement. Credentials come
                        from --steam-user/--steam-pass,
                        ZC_STEAM_USER/ZC_STEAM_PASS, or ~/.steam/credentials;
                        a flag is visible to every process on the box, so
                        prefer the file or the environment
  --for-lua LUA         the fix's own lua, pinning the build it was made for.
                        Used by --fetch and by `zaku fixapply`
  --from ZIP            a fix archive you already have, for --fetch
"####,
    ),
    (
        "get",
        r####"usage: zaku get [-h] [--manifest-source {mirror,archive,cdn,auto}]
                [--provider PROVIDER] [--out OUT] [--allow-in-steam-library]
                [--os {windows,linux,macos}] [--branch BRANCH]
                [--emit {files,library}] [--only ONLY] [--exclude EXCLUDE]
                [--include-language] [--depotkey HEX] [--keys-file PATH]
                [--allow-suspect-key] [--no-config-vdf] [--no-keydb]
                [--no-manifesthub] [--entitlement {auto,on,off}] [--app-info]
                [--steam-root STEAM_ROOT] [--library LIBRARY]
                [--connections CONNECTIONS] [--depotdownloader PATH]
                [--max-threads N] [--username USERNAME] [--password PASSWORD]
                [--log-run] [--no-validate] [--keep-going] [--dry-run]
                [--json] [--quiet] [--cellid CELLID] [--lancache]
                [--max-downloads N]
                [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --manifest-source {mirror,archive,cdn,auto}
                        where to fetch a manifest the package does not carry:
                        'mirror' (one HTTPS GET, no fallback), 'archive' (the
                        Internet Archive's snapshot of ManifestHub -- a second
                        host with no key, keyed by app id), 'cdn' (a request
                        code from a third-party service, then the manifest
                        from Valve's own content host), or 'auto' (the default
                        -- the mirror, then the archive, then the content
                        host, and each later one only when the one before it
                        said it did not have that build rather than that it
                        could not answer)
  --provider PROVIDER   ryuu, hubcap, local, or a path to a package directory
                        / .zip / .lua (default: the first configured of ryuu
                        then hubcap)
  --out OUT             where downloads go (default: {ROOT})
  --allow-in-steam-library
                        allow --out inside a directory that has a steamapps/.
                        Nothing is ever written inside steamapps/ -- a
                        download lands in <out>/<installdir> -- but Steam and
                        the disk will disagree about what the library
                        contains, so this is opt-in
  --os {windows,linux,macos}
                        which platform's content to fetch (default: windows,
                        so a Linux host can fetch Windows builds)
  --branch BRANCH       branch to fetch (default: public)
  --emit {files,library}
                        files: depot contents only. library: also write an
                        appmanifest and register it in a Steam library
                        (default: files)
  --only ONLY           comma-separated depot ids to fetch
  --exclude EXCLUDE     comma-separated depot ids to skip
  --include-language    also fetch language depots
  --depotkey HEX        a 64-hex depot key, for a package whose lua carries
                        none
  --keys-file PATH      a key.vdf of 'depot;key' lines
  --allow-suspect-key   use a key from the community database even though it
                        cannot be told apart from a content hash
  --no-config-vdf       do not read depot keys from Steam's config.vdf
  --no-keydb            do not read the community key database
  --no-manifesthub      do not cross-check community keys against ManifestHub.
                        By default a pool key that ManifestHub also publishes
                        is usable without --allow-suspect-key; a disagreement
                        keeps the pool value and stays suspect
  --entitlement {auto,on,off}
                        consult the Steam install for a depot key this package
                        does not carry. off (the default): never. auto: use
                        the component if it is already installed. on: install
                        it first, which writes a lua into the Steam install
  --app-info            ask Steam for the app's depot metadata. Buys depot
                        names and oslist, which platform filtering otherwise
                        has to guess at, at the cost of a round trip and a
                        working steamcmd
  --steam-root STEAM_ROOT
                        the Steam install to write the lua into
  --library LIBRARY     a Steam library root for --emit library
  --connections CONNECTIONS
                        concurrent chunk downloads per depot. This and --max-
                        threads are the same knob: both reach
                        DepotDownloaderMod's -max-downloads, and --max-threads
                        wins if both are given. Omit both to leave the tool's
                        own default alone
  --depotdownloader PATH
                        a DepotDownloaderMod executable, for a second install
                        or a build this did not download. One process is
                        started per depot: its -manifestfile takes a single
                        manifest, so depots cannot be batched into one process
  --max-threads N       DepotDownloaderMod's own thread count; 0 leaves its
                        default alone
  --username USERNAME   Steam account to authenticate with. Omit to use the
                        credentials already on this machine
  --password PASSWORD   Steam password. Prefer ZC_STEAM_PASS or
                        ~/.steam/credentials: a flag is visible to every
                        process on the box
  --log-run             append one JSONL line per depot to
                        <out>/.zaku/logs/<appid>-<time>.jsonl. Records which
                        depots and builds were fetched; never records key
                        values
  --no-validate         trust a file of the right size without re-hashing it.
                        Faster on a resume, and wrong on a partial one: depot
                        files are preallocated, so size proves nothing
  --keep-going          carry on with the next depot after one fails
  --dry-run             print the plan and stop
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
"####,
    ),
    (
        "getraw",
        r####"usage: zaku getraw [-h] [--manifest-source {mirror,archive,cdn,auto}]
                   [--provider PROVIDER] [--out OUT]
                   [--allow-in-steam-library] [--os {windows,linux,macos}]
                   [--branch BRANCH] [--emit {files,library}] [--only ONLY]
                   [--exclude EXCLUDE] [--include-language] [--depotkey HEX]
                   [--keys-file PATH] [--allow-suspect-key] [--no-config-vdf]
                   [--no-keydb] [--no-manifesthub]
                   [--entitlement {auto,on,off}] [--app-info]
                   [--steam-root STEAM_ROOT] [--library LIBRARY]
                   [--connections CONNECTIONS] [--depotdownloader PATH]
                   [--max-threads N] [--username USERNAME]
                   [--password PASSWORD] [--log-run] [--no-validate]
                   [--keep-going] [--dry-run] [--json] [--quiet]
                   [--cellid CELLID] [--lancache] [--max-downloads N]
                   [--app-id N] [--depot DEPOT:MANIFEST] [--depot-file PATH]
                   [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --manifest-source {mirror,archive,cdn,auto}
                        where to fetch a manifest the package does not carry:
                        'mirror' (one HTTPS GET, no fallback), 'archive' (the
                        Internet Archive's snapshot of ManifestHub -- a second
                        host with no key, keyed by app id), 'cdn' (a request
                        code from a third-party service, then the manifest
                        from Valve's own content host), or 'auto' (the default
                        -- the mirror, then the archive, then the content
                        host, and each later one only when the one before it
                        said it did not have that build rather than that it
                        could not answer)
  --provider PROVIDER   ryuu, hubcap, local, or a path to a package directory
                        / .zip / .lua (default: the first configured of ryuu
                        then hubcap)
  --out OUT             where downloads go (default: {ROOT})
  --allow-in-steam-library
                        allow --out inside a directory that has a steamapps/.
                        Nothing is ever written inside steamapps/ -- a
                        download lands in <out>/<installdir> -- but Steam and
                        the disk will disagree about what the library
                        contains, so this is opt-in
  --os {windows,linux,macos}
                        which platform's content to fetch (default: windows,
                        so a Linux host can fetch Windows builds)
  --branch BRANCH       branch to fetch (default: public)
  --emit {files,library}
                        files: depot contents only. library: also write an
                        appmanifest and register it in a Steam library
                        (default: files)
  --only ONLY           comma-separated depot ids to fetch
  --exclude EXCLUDE     comma-separated depot ids to skip
  --include-language    also fetch language depots
  --depotkey HEX        a 64-hex depot key, for a package whose lua carries
                        none
  --keys-file PATH      a key.vdf of 'depot;key' lines
  --allow-suspect-key   use a key from the community database even though it
                        cannot be told apart from a content hash
  --no-config-vdf       do not read depot keys from Steam's config.vdf
  --no-keydb            do not read the community key database
  --no-manifesthub      do not cross-check community keys against ManifestHub.
                        By default a pool key that ManifestHub also publishes
                        is usable without --allow-suspect-key; a disagreement
                        keeps the pool value and stays suspect
  --entitlement {auto,on,off}
                        consult the Steam install for a depot key this package
                        does not carry. off (the default): never. auto: use
                        the component if it is already installed. on: install
                        it first, which writes a lua into the Steam install
  --app-info            ask Steam for the app's depot metadata. Buys depot
                        names and oslist, which platform filtering otherwise
                        has to guess at, at the cost of a round trip and a
                        working steamcmd
  --steam-root STEAM_ROOT
                        the Steam install to write the lua into
  --library LIBRARY     a Steam library root for --emit library
  --connections CONNECTIONS
                        concurrent chunk downloads per depot. This and --max-
                        threads are the same knob: both reach
                        DepotDownloaderMod's -max-downloads, and --max-threads
                        wins if both are given. Omit both to leave the tool's
                        own default alone
  --depotdownloader PATH
                        a DepotDownloaderMod executable, for a second install
                        or a build this did not download. One process is
                        started per depot: its -manifestfile takes a single
                        manifest, so depots cannot be batched into one process
  --max-threads N       DepotDownloaderMod's own thread count; 0 leaves its
                        default alone
  --username USERNAME   Steam account to authenticate with. Omit to use the
                        credentials already on this machine
  --password PASSWORD   Steam password. Prefer ZC_STEAM_PASS or
                        ~/.steam/credentials: a flag is visible to every
                        process on the box
  --log-run             append one JSONL line per depot to
                        <out>/.zaku/logs/<appid>-<time>.jsonl. Records which
                        depots and builds were fetched; never records key
                        values
  --no-validate         trust a file of the right size without re-hashing it.
                        Faster on a resume, and wrong on a partial one: depot
                        files are preallocated, so size proves nothing
  --keep-going          carry on with the next depot after one fails
  --dry-run             print the plan and stop
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
  --app-id N            the app these depots belong to. Required:
                        DepotDownloaderMod addresses the CDN session by app,
                        and a depot id does not imply its app
  --depot DEPOT:MANIFEST
                        a depot:manifest pair, repeatable, e.g.
                        4783782:2652132447606849432
  --depot-file PATH     a file of depot:manifest pairs, one per line
"####,
    ),
    (
        "harvest",
        r####"usage: zaku harvest [-h] [--library LIBRARY] [--json] [--quiet]
                    [--max-running MAX_RUNNING]

options:
  -h, --help            show this help message and exit
  --library LIBRARY     a Steam library root, or its steamapps folder
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
"####,
    ),
    (
        "info",
        r####"usage: zaku info [-h] [--folder FOLDER] [--branch BRANCH] [--out OUT]
                 [--include-shared] [--validate] [--dry-run]
                 [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                 [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                 [--steam-home STEAM_HOME] [--json] [--quiet]
                 [--max-running MAX_RUNNING] [--all]
                 [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --folder FOLDER       a directory the game is installed in; proved from
                        rather than searched for
  --branch BRANCH       branch to fetch (default: public)
  --out OUT             where downloads go (default: {ROOT})
  --include-shared      also fetch shared config depots (ids under 1000),
                        which are not needed to run the game
  --validate            re-check every file against its manifest (slow)
  --dry-run             work out the plan and stop
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --all                 include shared config depots in the table
"####,
    ),
    (
        "library",
        r####"usage: zaku library [-h] [--app APPID] [--paths] [--json]

options:
  -h, --help   show this help message and exit
  --app APPID  every fetch of one app, oldest first, rather than the latest
               one
  --paths      resolve each recorded folder and say whether it is still there
  --json       machine-readable on stdout; everything else on stderr
"####,
    ),
    (
        "licenses",
        r####"usage: zaku licenses [-h] [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                     [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                     [--steam-home STEAM_HOME] [--json] [--quiet]
                     [--max-running MAX_RUNNING]

options:
  -h, --help            show this help message and exit
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
"####,
    ),
    (
        "luatools",
        r####"usage: zaku luatools [-h] [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                     [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                     [--steam-home STEAM_HOME] [--json] [--quiet]
                     [--max-running MAX_RUNNING] [--cellid CELLID]
                     [--lancache] [--max-downloads N]
                     [--manifest-source {mirror,archive,cdn,auto}] [--os OS]
                     [--all-platforms] [--app APP] [--out OUT]
                     [--branch BRANCH] [--public] [--login]
                     [--config-vdf PATH] [--no-config-vdf] [--keep-going]
                     [--validate] [--max-threads MAX_THREADS] [--dry-run]
                     package

positional arguments:
  package               the <appid>.zip LuaTools serves, or an unpacked
                        folder, a .lua or a .manifest

options:
  -h, --help            show this help message and exit
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
  --manifest-source {mirror,archive,cdn,auto}
                        where to fetch a manifest the package does not carry:
                        'mirror' (one HTTPS GET, no fallback), 'archive' (the
                        Internet Archive's snapshot of ManifestHub -- a second
                        host with no key, keyed by app id), 'cdn' (a request
                        code from a third-party service, then the manifest
                        from Valve's own content host), or 'auto' (the default
                        -- the mirror, then the archive, then the content
                        host, and each later one only when the one before it
                        said it did not have that build rather than that it
                        could not answer)
  --os OS               keep only the depots whose name says they hold content
                        for this platform (windows, linux, macos). Empty keeps
                        everything, which is what it did until this flag
                        existed -- so `fixes --fetch` fetched whatever the lua
                        pinned, including a `[(linux, 64-bit)]` depot, at the
                        cost of bandwidth, disk and one of the service's 25
                        fetches a day. A depot whose name carries no platform
                        word is KEPT; only one the name positively places
                        elsewhere is dropped
  --all-platforms       keep every platform's depots, whatever --os says
  --app APP             app id, when the package has no lua that names one
  --out OUT             where downloads go (default: {ROOT})
  --branch BRANCH       branch to read the current manifest from, with
                        --public
  --public              ask steamcmd what the app currently ships and prefer
                        that over a commented pin; needs steamcmd and network
  --login               download as the logged-in account instead of
                        anonymously; for depots needing an entitlement rather
                        than only a key
  --config-vdf PATH     a Steam config/config.vdf to read depot keys from
                        (default: looked for in the usual places)
  --no-config-vdf       use only the keys in the lua
  --keep-going          carry on with the next depot after one fails
  --validate            re-check every file even on a fresh destination
  --max-threads MAX_THREADS
                        concurrent chunk downloads per depot
  --dry-run             work out the plan and stop
"####,
    ),
    (
        "onlinefix",
        r####"usage: zaku onlinefix [-h] [--name TITLE] [--search TEXT] [--keep PATH]
                      [--dry-run] [--json]
                      [game]

positional arguments:
  game           the game directory to install into

options:
  -h, --help     show this help message and exit
  --name TITLE   title to search for. Default: the folder's own name, which is
                 right when it was named after the game
  --search TEXT  only search, and list the ranked matches
  --keep PATH    copy the downloaded archive here before it is deleted
  --dry-run      unpack and list what would be written, then stop
  --json
"####,
    ),
    (
        "owned",
        r####"usage: zaku owned [-h] [--library LIBRARY] [--json] [--quiet]
                  [--max-running MAX_RUNNING]

options:
  -h, --help            show this help message and exit
  --library LIBRARY     a Steam library root, or its steamapps folder
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
"####,
    ),
    (
        "plan",
        r####"usage: zaku plan [-h] [--manifest-source {mirror,archive,cdn,auto}]
                 [--provider PROVIDER] [--out OUT] [--allow-in-steam-library]
                 [--os {windows,linux,macos}] [--branch BRANCH]
                 [--emit {files,library}] [--only ONLY] [--exclude EXCLUDE]
                 [--include-language] [--depotkey HEX] [--keys-file PATH]
                 [--allow-suspect-key] [--no-config-vdf] [--no-keydb]
                 [--no-manifesthub] [--entitlement {auto,on,off}] [--app-info]
                 [--steam-root STEAM_ROOT] [--library LIBRARY]
                 [--connections CONNECTIONS] [--depotdownloader PATH]
                 [--max-threads N] [--username USERNAME] [--password PASSWORD]
                 [--log-run] [--no-validate] [--keep-going] [--dry-run]
                 [--json] [--quiet] [--cellid CELLID] [--lancache]
                 [--max-downloads N]
                 [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --manifest-source {mirror,archive,cdn,auto}
                        where to fetch a manifest the package does not carry:
                        'mirror' (one HTTPS GET, no fallback), 'archive' (the
                        Internet Archive's snapshot of ManifestHub -- a second
                        host with no key, keyed by app id), 'cdn' (a request
                        code from a third-party service, then the manifest
                        from Valve's own content host), or 'auto' (the default
                        -- the mirror, then the archive, then the content
                        host, and each later one only when the one before it
                        said it did not have that build rather than that it
                        could not answer)
  --provider PROVIDER   ryuu, hubcap, local, or a path to a package directory
                        / .zip / .lua (default: the first configured of ryuu
                        then hubcap)
  --out OUT             where downloads go (default: {ROOT})
  --allow-in-steam-library
                        allow --out inside a directory that has a steamapps/.
                        Nothing is ever written inside steamapps/ -- a
                        download lands in <out>/<installdir> -- but Steam and
                        the disk will disagree about what the library
                        contains, so this is opt-in
  --os {windows,linux,macos}
                        which platform's content to fetch (default: windows,
                        so a Linux host can fetch Windows builds)
  --branch BRANCH       branch to fetch (default: public)
  --emit {files,library}
                        files: depot contents only. library: also write an
                        appmanifest and register it in a Steam library
                        (default: files)
  --only ONLY           comma-separated depot ids to fetch
  --exclude EXCLUDE     comma-separated depot ids to skip
  --include-language    also fetch language depots
  --depotkey HEX        a 64-hex depot key, for a package whose lua carries
                        none
  --keys-file PATH      a key.vdf of 'depot;key' lines
  --allow-suspect-key   use a key from the community database even though it
                        cannot be told apart from a content hash
  --no-config-vdf       do not read depot keys from Steam's config.vdf
  --no-keydb            do not read the community key database
  --no-manifesthub      do not cross-check community keys against ManifestHub.
                        By default a pool key that ManifestHub also publishes
                        is usable without --allow-suspect-key; a disagreement
                        keeps the pool value and stays suspect
  --entitlement {auto,on,off}
                        consult the Steam install for a depot key this package
                        does not carry. off (the default): never. auto: use
                        the component if it is already installed. on: install
                        it first, which writes a lua into the Steam install
  --app-info            ask Steam for the app's depot metadata. Buys depot
                        names and oslist, which platform filtering otherwise
                        has to guess at, at the cost of a round trip and a
                        working steamcmd
  --steam-root STEAM_ROOT
                        the Steam install to write the lua into
  --library LIBRARY     a Steam library root for --emit library
  --connections CONNECTIONS
                        concurrent chunk downloads per depot. This and --max-
                        threads are the same knob: both reach
                        DepotDownloaderMod's -max-downloads, and --max-threads
                        wins if both are given. Omit both to leave the tool's
                        own default alone
  --depotdownloader PATH
                        a DepotDownloaderMod executable, for a second install
                        or a build this did not download. One process is
                        started per depot: its -manifestfile takes a single
                        manifest, so depots cannot be batched into one process
  --max-threads N       DepotDownloaderMod's own thread count; 0 leaves its
                        default alone
  --username USERNAME   Steam account to authenticate with. Omit to use the
                        credentials already on this machine
  --password PASSWORD   Steam password. Prefer ZC_STEAM_PASS or
                        ~/.steam/credentials: a flag is visible to every
                        process on the box
  --log-run             append one JSONL line per depot to
                        <out>/.zaku/logs/<appid>-<time>.jsonl. Records which
                        depots and builds were fetched; never records key
                        values
  --no-validate         trust a file of the right size without re-hashing it.
                        Faster on a resume, and wrong on a partial one: depot
                        files are preallocated, so size proves nothing
  --keep-going          carry on with the next depot after one fails
  --dry-run             print the plan and stop
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --cellid CELLID       CDN cell to fetch from. Omit for the one Steam
                        suggests; set it to pick a nearer edge, which is the
                        one download setting that can change the speed
                        materially on a fast line
  --lancache            use a LAN cache if one is configured. No effect on a
                        first fetch -- it only has something to serve on a re-
                        download
  --max-downloads N     same knob as --max-threads, under the name the flag
                        has on the binary. Whichever is given, this command
                        says which it used
"####,
    ),
    (
        "probe",
        r####"usage: zaku probe [-h] [--json] [--quiet] [--max-running MAX_RUNNING] folder

positional arguments:
  folder

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
"####,
    ),
    (
        "provider",
        r####"usage: zaku provider [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                     [--manifest-source {mirror,archive,cdn,auto}]
                     [{list,status}]

positional arguments:
  {list,status}

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --manifest-source {mirror,archive,cdn,auto}
                        where to fetch a manifest the package does not carry:
                        'mirror' (one HTTPS GET, no fallback), 'archive' (the
                        Internet Archive's snapshot of ManifestHub -- a second
                        host with no key, keyed by app id), 'cdn' (a request
                        code from a third-party service, then the manifest
                        from Valve's own content host), or 'auto' (the default
                        -- the mirror, then the archive, then the content
                        host, and each later one only when the one before it
                        said it did not have that build rather than that it
                        could not answer)
"####,
    ),
    (
        "scan",
        r####"usage: zaku scan [-h] [--list LIST] [--all-under DIR] [--json] [--quiet]
                 [game ...]

positional arguments:
  game             one or more game directories

options:
  -h, --help       show this help message and exit
  --list LIST      a file of game directories, one per line, or - for standard
                   input
  --all-under DIR  every directory under DIR that holds an executable directly
  --json           machine-readable on stdout; everything else on stderr
  --quiet          less output
"####,
    ),
    (
        "search",
        r####"usage: zaku search [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                   [--limit LIMIT]
                   query

positional arguments:
  query

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --limit LIMIT
"####,
    ),
    (
        "tools",
        r####"usage: zaku tools [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                  [--force] [--no-steamcmd] [--no-depotdownloader]
                  [{status,install,manifest}]

positional arguments:
  {status,install,manifest}

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --force               re-fetch even if present
  --no-steamcmd
  --no-depotdownloader
"####,
    ),
    (
        "tui",
        r####"usage: zaku tui [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                [--out OUT] [--no-colour] [--textual] [--render-once]
                [--size SIZE] [--view {,sources,fixes,runs,creds}]

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --out OUT             where downloads started from the interface should go
  --no-colour, --no-color
                        no colour at all: an ascii box and no gradient, which
                        is also what a console without VT gets regardless
  --textual             the widget front end: real scrolling, mouse and a live
                        log. Needs the `textual` package installed
  --render-once         print one frame and exit, for a pipe or a check
  --size SIZE           COLSxROWS to lay the frame out for, with --render-once
  --view {,sources,fixes,runs,creds}
                        which view to draw, with --render-once: the page's
                        tabs, which the terminal cycles with tab
"####,
    ),
    (
        "upload",
        r####"usage: zaku upload [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                   [--to HOSTS] [--token TOKEN] [--timeout TIMEOUT]
                   [--parallel N] [--hosts] [--status] [--dry-run]
                   [PATH ...]

positional arguments:
  PATH                  one or more files, usually what `zaku archive` made

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --to HOSTS            comma-separated hosts: fileditch, 0807, dropdrive,
                        vikingfile, filesyard, origrid. Default: every host
                        this can send to, which is the point of having more
                        than one
  --token TOKEN         login token for hosts that take one; otherwise the key
                        stored in the page's Keys view, or $ZAKU_UPLOAD_TOKEN.
                        Sent in a header only, never in a URL
  --timeout TIMEOUT     seconds per socket operation (default: 60)
  --parallel N          parts in flight at once, where a host hands out one
                        URL per part (default: 4; 1 sends them one at a time,
                        16 is the ceiling)
  --hosts               list the hosts and whether they can be uploaded to
  --status              ask matchaup.my whether each host is up right now, and
                        print it beside the host table. One slow request
                        covers every host; one it published no check for is
                        `unknown`, not `down`, and a feed that cannot be read
                        exits 2
  --dry-run             resolve the hosts and check the limits, and stop
"####,
    ),
    (
        "verify",
        r####"usage: zaku verify [-h] [--folder FOLDER] [--branch BRANCH] [--out OUT]
                   [--include-shared] [--validate] [--dry-run]
                   [--steam-user STEAM_USER] [--steam-pass STEAM_PASS]
                   [--steamcmd STEAMCMD] [--depotdownloader DEPOTDOWNLOADER]
                   [--steam-home STEAM_HOME] [--json] [--quiet]
                   [--max-running MAX_RUNNING] [--include-language]
                   [--depot-ids A,B,C] [--skip-depot A,B,C] [--public]
                   [app]

positional arguments:
  app                   an app id, or a game name to look up

options:
  -h, --help            show this help message and exit
  --folder FOLDER       a directory the game is installed in; proved from
                        rather than searched for
  --branch BRANCH       branch to fetch (default: public)
  --out OUT             where downloads go (default: {ROOT})
  --include-shared      also fetch shared config depots (ids under 1000),
                        which are not needed to run the game
  --validate            re-check every file against its manifest (slow)
  --dry-run             work out the plan and stop
  --steam-user STEAM_USER
                        Steam username; blank means anonymous
  --steam-pass STEAM_PASS
                        Steam password; leave blank to let Steam Guard prompt
  --steamcmd STEAMCMD   path to steamcmd
  --depotdownloader DEPOTDOWNLOADER
                        path to DepotDownloader
  --steam-home STEAM_HOME
                        where steamcmd keeps its own library metadata
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --include-language    also check language depots
  --depot-ids A,B,C     check only these depot ids
  --skip-depot A,B,C    do not check these depot ids
  --public              also ask steamcmd what the app currently ships, so a
                        folder whose build has moved on says so; needs
                        steamcmd and network, and is off by default because a
                        folder carrying its own build record is verified
                        without it
"####,
    ),
    (
        "web",
        r####"usage: zaku web [-h] [--json] [--quiet] [--max-running MAX_RUNNING]
                [--host HOST] [--port PORT] [--token TOKEN] [--out OUT]

options:
  -h, --help            show this help message and exit
  --json                machine-readable result on stdout; everything else
                        stays on stderr
  --quiet               less output
  --max-running MAX_RUNNING
                        how many downloads at once (default: 2)
  --host HOST           address to bind (default: loopback only, which is the
                        only safe default for something that patches games)
  --port PORT           port to bind; 0 takes any free one (default: 8074)
  --token TOKEN         require this token on every request; $ZAKU_TOKEN
                        otherwise. Worth setting for anything but loopback
  --out OUT             where downloads started from this page should go.
                        Inherited rather than declared, and that is the whole
                        fix: `build_parser` applies a config file's defaults
                        to every parser it *builds*, and a subparser created
                        straight with `sub.add_parser` is not one of them --
                        only the top-level parser and every parent from
                        `shared()` are. A flag declared on the subparser alone
                        would therefore never see the config, so the server
                        would hand every job `~/zakuro-depots` while the
                        command line wrote to `C:/Games`, and nothing would
                        say so. `--max-running` rides in on the `out` parent,
                        and that is the cap the page's RHYTHM dial reads.
"####,
    ),
];

/// The default download root: `Path.home() / "zakuro-depots"`, as Python prints it.
pub fn default_root() -> String {
    let home = crate::units::home_dir().unwrap_or_default();
    if home.is_empty() {
        return "zakuro-depots".to_string();
    }
    crate::units::join_path(&home, "zakuro-depots")
}

/// `textwrap.wrap(text, width)` for the one help line that holds a path: break at
/// spaces and after hyphens, split a word wider than the line.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut pieces: Vec<(String, bool)> = Vec::new();
    for word in text.split(' ') {
        let mut piece = String::new();
        let mut first = true;
        for ch in word.chars() {
            piece.push(ch);
            if ch == '-' {
                pieces.push((std::mem::take(&mut piece), first));
                first = false;
            }
        }
        if !piece.is_empty() {
            pieces.push((piece, first));
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (piece, needs_space) in pieces {
        let sep = if cur.is_empty() || !needs_space { 0 } else { 1 };
        if cur.chars().count() + sep + piece.chars().count() <= width {
            if sep == 1 {
                cur.push(' ');
            }
            cur.push_str(&piece);
            continue;
        }
        if !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        let mut rest = piece.as_str();
        while rest.chars().count() > width {
            let cut = rest
                .char_indices()
                .nth(width)
                .map(|(idx, _)| idx)
                .unwrap_or(rest.len());
            lines.push(rest[..cut].to_string());
            rest = &rest[cut..];
        }
        cur.push_str(rest);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Fills `{ROOT}` with the runtime default root and rewraps its help line the way
/// argparse wraps at 78 columns (help column 24, so help width 54).
fn render(template: &str) -> String {
    if !template.contains("{ROOT}") {
        return template.to_string();
    }
    let root = default_root();
    let heading = "  --out OUT             ";
    let body = format!("where downloads go (default: {root})");
    let wrapped = wrap(&body, 54).join(&format!("\n{}", " ".repeat(24)));
    let old = format!("{heading}where downloads go (default: {{ROOT}})");
    template.replace(&old, &format!("{heading}{wrapped}"))
}

pub fn subcommand(name: &str) -> Option<String> {
    SUBCOMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, t)| render(t))
}
