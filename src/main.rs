//! seogo command line.

use clap::{Parser, Subcommand};
use seogo::store::Workspace;
use seogo::{migrate, runs, server, summary, tools, util, write};
use std::path::PathBuf;

mod cli;

/// A place to hear from several AI personas: plain files that give each a role,
/// a voice and a memory, served over MCP.
#[derive(Parser)]
#[command(
    name = "seogo",
    version = util::version(),
    about,
    after_help = "The workspace defaults to $SEOGO_WORKSPACE or the current directory; the config to <workspace>/seogo.toml.\nBackends: markdown:<dir> or sqlite:<file>."
)]
struct Cli {
    /// Workspace folder.
    #[arg(long, global = true)]
    workspace: Option<PathBuf>,
    /// Config file (default <workspace>/seogo.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the MCP server (default: stdio). Hooks come only from the per-computer local config.
    Serve {
        #[arg(long, conflicts_with = "stdio")]
        http: bool,
        #[arg(long)]
        stdio: bool,
        #[arg(long)]
        port: Option<u16>,
        /// stdio: never hand calls to the running HTTP server.
        #[arg(long, conflicts_with = "http")]
        direct: bool,
    },
    /// Query a running HTTP server's /health.
    Status,
    /// Load everything and run all checks; always prints JSON (exit 1 on errors).
    Check,
    /// Print a context bundle (asks a running server first, else reads the files).
    Bundle {
        name: Option<String>,
        target: Option<String>,
        #[arg(long)]
        room: Option<String>,
        #[arg(long, value_delimiter = ',')]
        people: Vec<String>,
        /// The message to answer: whom it calls speaks. Reads the files directly, like --pick and --have.
        #[arg(long = "for", conflicts_with = "size")]
        message: Option<String>,
        /// Take this many members at random: besides --people, or when --for calls nobody.
        #[arg(long, conflicts_with = "size")]
        pick: Option<usize>,
        /// Leave out what the conversation has: "room" and personas.
        #[arg(long, value_delimiter = ',')]
        have: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        include: Vec<String>,
        #[arg(long, default_value = "markdown", value_parser = ["markdown", "json"])]
        format: String,
        /// Read the files even when a server runs.
        #[arg(long)]
        direct: bool,
        /// Print how large the text is and what takes the room, as JSON, instead
        /// of the text, without the lines of the faces. Without a target: every
        /// target. Always reads the files.
        #[arg(long)]
        size: bool,
        /// Print the time taken to stderr.
        #[arg(long)]
        time: bool,
        /// Append the room and its token (from .seogo/client.toml) as an HTML comment.
        #[arg(long)]
        with_room_token: bool,
    },
    /// Call one MCP tool: seogo call <tool> --json '{...}' (or --json - for stdin).
    /// A server that runs for the workspace does the call; without one this process does.
    Call {
        tool: String,
        #[arg(long, default_value = "{}")]
        json: String,
        /// The number of this write (made up when not given, and shown in the
        /// answer). The same number and arguments again never write twice.
        #[arg(long)]
        request_id: Option<String>,
        /// Do the call in this process even when a server runs.
        #[arg(long)]
        direct: bool,
        /// Seconds to wait for the server's answer.
        #[arg(long, default_value_t = 60)]
        wait: u64,
    },
    /// One node as JSON.
    Get {
        id: String,
        #[arg(long = "type")]
        ty: Option<String>,
        #[arg(long, value_delimiter = ',')]
        docs: Vec<String>,
    },
    /// Nodes of one type as JSON (optionally filtered, only some fields).
    Query {
        #[arg(value_name = "TYPE")]
        ty: String,
        /// Filter as JSON, e.g. '{"field": "status", "eq": "active"}'.
        #[arg(long)]
        filter: Option<String>,
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
    },
    /// Full-text search.
    Search {
        #[arg(required = true)]
        text: Vec<String>,
        #[arg(long = "type")]
        ty: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Print every alias (for leak-check deny lists).
    Aliases {
        #[arg(long = "type")]
        ty: Option<String>,
    },
    /// Legacy Markdown memories -> configured store.
    Import {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long, requires = "owner")]
        file: Option<String>,
    },
    /// Configured store -> another store. Private memory is left out.
    Export {
        #[arg(long)]
        to: String,
        /// Only the private memory, to take it to another computer or keep a copy.
        #[arg(long)]
        private_only: bool,
        #[arg(long)]
        merge: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Copy memories between stores (backend:path).
    Migrate {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long)]
        merge: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Memory commands.
    Memory {
        #[command(subcommand)]
        cmd: MemCmd,
    },
    /// A person approves a gated change (interactive terminal only); no code lists pending ones.
    Approve {
        code: Option<String>,
        #[arg(long)]
        list: bool,
    },
    /// Give somebody, a room or another node another name everywhere: fields, folder, photos, texts and memories.
    /// Asks what is open and shows everything before it writes.
    Rename {
        /// Id or current name.
        #[arg(required_unless_present = "from")]
        id: Option<String>,
        #[arg(long)]
        name: Option<String>,
        /// The name in the name of the folder, e.g. "yun-gaon".
        #[arg(long)]
        slug: Option<String>,
        /// Another word for the same: old=new, or old= to leave it as it is.
        #[arg(long)]
        word: Vec<String>,
        /// A JSON file with the `changes` of several at once.
        #[arg(long, conflicts_with_all = ["id", "name", "slug", "word"])]
        from: Option<PathBuf>,
        /// The numbered places to change too: 1,2 or all or none.
        #[arg(long)]
        choose: Option<String>,
        /// Files, folders and memories that stay as they are.
        #[arg(long, value_delimiter = ',')]
        skip: Vec<String>,
        /// Records of the past to change as well: paths or "dated".
        #[arg(long, value_delimiter = ',')]
        past: Vec<String>,
        /// Only the memories on this computer, after another computer changed the name.
        #[arg(long)]
        memory: bool,
        /// Every other computer has synced, or an older seogo there does not matter: go on.
        #[arg(long)]
        old_pcs: bool,
        /// Only count where the old names are left; changes nothing.
        #[arg(long, conflicts_with_all = ["name", "slug", "word", "from", "memory"])]
        left: bool,
        /// The code of what was shown (without a terminal).
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Commit files seogo changed since the last commit (never pushes).
    Commit {
        #[arg(long)]
        dry_run: bool,
    },
    /// Put every write that is answered but still waits into the files now
    /// (`[accept] mode = "async"`). Exit code 1 when something is left.
    Flush {
        /// Also answer no more writes early until the server is restarted: before
        /// an older seogo or `mode = "sync"` takes over.
        #[arg(long)]
        stop: bool,
        /// Go on without the answered writes in an accept log that is gone for
        /// good. Not when its drive is only not connected.
        #[arg(long)]
        accept_loss: bool,
    },
    /// Share with other computers: commit seogo's changes, pull with rebase, check;
    /// push only with --push after confirmation. Tags are never pushed.
    Sync {
        /// Show what would happen (fetches, but changes nothing else).
        #[arg(long)]
        dry_run: bool,
        /// Push afterwards (asks for confirmation unless --yes).
        #[arg(long)]
        push: bool,
        /// Confirm the push without asking.
        #[arg(long, requires = "push")]
        yes: bool,
        /// Push only what `push_plan` in the answer of `seogo sync` showed, by its code.
        #[arg(long, requires = "push", conflicts_with_all = ["yes", "dry_run"], value_name = "CODE")]
        plan: Option<String>,
        /// Only fetch, and only what needs no decision of a person: nothing is pushed. This is what a server does by
        /// itself after `seogo setup --apply --receive 30`.
        #[arg(long, conflicts_with_all = ["push", "dry_run"])]
        receive: bool,
    },
    /// What was written, by room, and whether it is committed and pushed: for a
    /// person to read. The last 24 hours, one day or some days. Only reads.
    Summary {
        /// One day (YYYY-MM-DD), by the clock of the workspace.
        #[arg(long, conflicts_with = "days")]
        date: Option<String>,
        /// The last N days (default 1, at most 31).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=31))]
        days: Option<u32>,
        /// Only what somebody should look at, for a weekly job. Ends with 0 when there is something, or when that cannot be told, and with
        /// 3 when there is nothing. Without a server it checks the folder itself.
        #[arg(long)]
        needs_look: bool,
        /// Language of the text (default: $SEOGO_LANG, else the one of the folder).
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::summary::text::languages()))]
        lang: Option<String>,
        #[arg(long, default_value = "markdown", value_parser = ["markdown", "json"])]
        format: String,
    },
    /// How to set the workspace up, step by step, as an agent reads it (tool
    /// `workspace_guide`): without a topic what comes next. Only reads.
    Guide {
        #[arg(value_parser = clap::builder::PossibleValuesParser::new(guide_topics()))]
        topic: Option<String>,
        /// Language of the text (default: $SEOGO_LANG, else en).
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::guide::languages()))]
        lang: Option<String>,
        /// (`other-pc-role`, as the steps say it) write the whole message for the helper on another computer
        /// into a file of this PC; the value is the name of the bot that sends it. Prints JSON.
        #[arg(long, hide = true, value_name = "BOT")]
        from: Option<String>,
        /// Who goes along: the helper speaks as them.
        #[arg(long, hide = true, requires = "from")]
        person: Option<String>,
        /// Whoever is there comes home.
        #[arg(long, hide = true, requires = "from", conflicts_with = "person")]
        home: bool,
        /// The name label, when it is not the label of the person here.
        #[arg(long, hide = true, requires = "person")]
        label: Option<String>,
        /// In which languages the person answers, when a rule says it and not their own text.
        #[arg(long, hide = true, requires = "person")]
        speaks: Option<String>,
        /// A text that goes along with the card, one of `left_here` in the answer (repeat it for several).
        #[arg(long, hide = true, requires = "person")]
        doc: Vec<String>,
        #[arg(long, hide = true, requires = "person")]
        no_face: bool,
        /// Once a day at this time an automation of the helper sends what waits to be told.
        #[arg(long, hide = true, requires = "person", value_name = "HH:MM")]
        daily: Option<String>,
    },
    /// Somebody new, with pictures, from the looks to the registered person: what an agent runs for the topic
    /// `newface` of the guide. Nothing is in the workspace before `register`. Prints JSON, with what comes `next`.
    Newface {
        #[command(subcommand)]
        cmd: NewfaceCmd,
    },
    /// What the hooks run that `setup` put into the settings of an agent program: for a long
    /// conversation, what its summary should keep. It reads the event from standard input.
    Hook {
        /// The program whose hook it is.
        client: String,
        #[arg(long, default_value = "en")]
        lang: String,
        /// The bundle that prepares a room.
        #[arg(long, default_value = "session")]
        bundle: String,
    },
    /// Set this computer up from .seogo/setup.toml (shows the plan; --apply carries it out).
    Setup {
        /// Carry the plan out (asks for confirmation unless --yes).
        #[arg(long)]
        apply: bool,
        #[arg(long, requires = "apply")]
        yes: bool,
        /// Carry out exactly the plan that was shown, by its code (`plan` in the
        /// answer of `seogo setup`). If anything changed since, nothing runs.
        #[arg(long, value_name = "CODE", requires = "apply", conflicts_with = "yes")]
        plan: Option<String>,
        /// Check again the command steps this computer recorded as set up.
        #[arg(long)]
        recheck: bool,
        /// Let an agent program on this computer answer from this workspace, e.g. a
        /// bot: its tools and a section in its instructions. `none`: no
        /// connection, and never ask. Remembered on this computer.
        #[arg(long, value_name = "CLIENT=NAME")]
        connect: Option<String>,
        /// The room of its main chat (needed when there are several).
        #[arg(long, value_name = "ROOM")]
        home_room: Option<String>,
        /// The language of the section and of what is said here (default: the one from before, $SEOGO_LANG, else the one
        /// the folder is written in).
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::connect::languages()))]
        lang: Option<String>,
        /// Its instructions say it in the user's own words; write no section.
        #[arg(long)]
        own_text: bool,
        /// A daily job of the connected program that commits what seogo wrote and posts the
        /// summary; `push` also sends every commit of the branch that is not on the remote
        /// yet, also those people made.
        #[arg(long, value_parser = ["commit", "push", "off"])]
        nightly: Option<String>,
        /// When the daily job runs (default 23:30).
        #[arg(long, value_name = "HH:MM")]
        nightly_at: Option<String>,
        /// A weekly job of the connected program that says what somebody should look at. It starts no agent in a week without anything.
        #[arg(long, value_parser = ["on", "off"])]
        weekly: Option<String>,
        /// When the weekly job runs (default "mon 09:00").
        #[arg(long, value_name = "DAY HH:MM")]
        weekly_at: Option<String>,
        /// The hooks that say, when a long conversation of a bot is made shorter, what the summary should keep, where the agent program has such hooks.
        /// They are on by themselves; `off` takes them out, and they stay out.
        #[arg(long, value_parser = ["on", "off"])]
        compact_hook: Option<String>,
        /// Open a chat for this room, with its name as the title, unless there is one.
        #[arg(long, value_name = "ROOM")]
        open_chat: Option<String>,
        /// Open a chat for every room that has none, one after another. In each the agent answers once.
        #[arg(long, conflicts_with = "open_chat")]
        open_chats: bool,
        /// After a changed name: tell the open chats of its rooms to prepare the room again. The number is `id` in
        /// the answer of node_rename. In each the agent answers once.
        #[arg(long, value_name = "NUMBER", conflicts_with_all = ["open_chat", "open_chats"])]
        tell_chats: Option<String>,
        /// How the other computers of this folder see this one, with the version of its seogo ("" = only a number). It is sent
        /// with the next `seogo sync`; in a public repository everybody sees it.
        #[arg(long, value_name = "NAME")]
        pc_name: Option<String>,
        /// Every so many minutes (5 to 1440) the server of this folder puts what other computers pushed into it, without
        /// asking. `off`: it does not.
        #[arg(long, value_name = "MINUTES|off")]
        receive: Option<String>,
        /// `on`: the server of this folder answers a write when it is safe on this computer, and puts it into the files later: for a
        /// computer whose disk is often slow. `off`: it answers when the files are written (the default). Only on this computer.
        #[arg(long, value_name = "on|off")]
        answer_first: Option<String>,
        /// The personas of this folder in the right sidebar of the connected program, under this name: a click calls one of them in
        /// the room that is chosen there. It is turned on there by a person. `none`: no panel, and never ask.
        #[arg(long, value_name = "NAME")]
        panel: Option<String>,
        /// The field that its list of everybody is grouped by, e.g. team ("" = the first room of each).
        #[arg(long, value_name = "FIELD")]
        panel_group: Option<String>,
        /// Where its pictures are, e.g. "{_path}/avatar.webp" ("" = the registered portraits).
        #[arg(long, value_name = "PATH")]
        panel_picture: Option<String>,
        /// The answer as JSON also at a terminal, with the text of every change. Without a terminal it always is JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check this computer against .seogo/setup.toml and the workspace (never runs setup.toml commands; without --fix it changes nothing).
    Doctor {
        /// `text` says it in plain words: what can be fixed, what a person should look at, and how much is good. Default: json, with --fix text.
        #[arg(long, value_parser = ["json", "text"])]
        format: Option<String>,
        /// Language of the text (default: $SEOGO_LANG, else the one of the folder).
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::summary::text::languages()))]
        lang: Option<String>,
        /// Show what seogo can fix by itself, ask, and do it. It deletes nothing and does not push.
        #[arg(long)]
        fix: bool,
        /// With --fix: do exactly what was shown with this code, without asking. For agents, after the person agreed.
        #[arg(long, requires = "fix", value_name = "CODE")]
        plan: Option<String>,
    },
    /// Copy excluded files to and from the per-computer mirror folder (never deletes).
    Mirror {
        /// Read every file that both sides have. Without it a file with the same size and time counts as the same.
        #[arg(long)]
        compare: bool,
        #[arg(long)]
        dry_run: bool,
        /// Whether this computer may copy private memory to its mirror folder. Copies nothing by itself.
        #[arg(long, value_parser = ["yes", "no"], conflicts_with_all = ["compare", "dry_run"])]
        private: Option<String>,
    },
    /// Begin: make a folder for a team, or join one that is there (a clone), and set this computer up for it. Asks what the options
    /// do not answer, and shows what it does on this computer before it does it.
    Init {
        /// The folder; it is made when it is not there. Without it: this one.
        dir: Option<PathBuf>,
        /// What this folder is.
        #[arg(long, value_parser = ["notes", "personas", "wiki"])]
        preset: Option<String>,
        /// With personas, who is in the first room: Seorangi, Bori and Dduktak (all), only Seorangi (one), or nobody and no room (no). yes is the same as all.
        #[arg(long, value_parser = ["all", "one", "no", "yes"])]
        starter: Option<String>,
        /// Language of the first persona.
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::starter::languages()))]
        lang: Option<String>,
        /// Who may write: nobody, agents memories only, or everything.
        #[arg(long, value_parser = ["read-only", "memory", "full"])]
        access: Option<String>,
        /// Asked something about themselves that is not written down, personas decide and remember it, ask you, or say that they do
        /// not know. For real people: unknown.
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::starter::PERSONAL))]
        personal: Option<String>,
        /// What world the personas live in, the background everybody shares: company, school, village, kingdom or
        /// ship from the list, or your own, e.g. "a small bakery" ("" = none).
        #[arg(long)]
        world: Option<String>,
        /// The name of that world.
        #[arg(long)]
        world_name: Option<String>,
        /// What everybody must know about that world; " / " between several facts.
        #[arg(long)]
        world_facts: Option<String>,
        /// Who you are in that world.
        #[arg(long)]
        user: Option<String>,
        /// What the personas call you.
        #[arg(long)]
        call: Option<String>,
        /// What you say about health, money and family: written down on this computer only, outside git.
        #[arg(long, value_parser = ["yes", "no"])]
        private: Option<String>,
        /// Rooms that may write, comma-separated ("" = none); each needs its token.
        #[arg(long)]
        rooms: Option<String>,
        /// Ask the owner before deletes and full replaces.
        #[arg(long, value_parser = ["yes", "no"])]
        confirm: Option<String>,
        /// Where memories are kept.
        #[arg(long, value_parser = ["markdown", "sqlite"])]
        memory: Option<String>,
        /// Port of the HTTP server.
        #[arg(long, value_parser = clap::value_parser!(u16))]
        port: Option<u16>,
        /// A pack (a folder, a zip or an address on GitHub) with personas, rooms and a world for the new folder. The first
        /// call only shows what is in it and gives a code; at a terminal it asks.
        #[arg(long, value_name = "FOLDER|ZIP|URL", conflicts_with_all = ["preset", "world", "world_name", "world_facts"])]
        pack: Option<PathBuf>,
        #[command(flatten)]
        choice: PackChoice,
        /// The code of the call before, after a person said yes to the pack.
        #[arg(long, value_name = "CODE", requires = "pack")]
        pack_code: Option<String>,
    },
    /// Put another version of seogo on this computer and restart its servers with it, one at a time. Shows what it does and asks
    /// first; when a server does not start, everything goes back. Also goes on with an update that was cut off.
    Update {
        /// This version, e.g. 0.5.1 (without it: the newest).
        #[arg(long, value_name = "VERSION", conflicts_with_all = ["from", "back"])]
        to: Option<String>,
        /// Files that are here already: a folder with the archive of a release and its SHA256SUMS. Nothing is downloaded.
        #[arg(long, value_name = "DIR", conflicts_with = "back")]
        from: Option<PathBuf>,
        /// The folder of the seogo that is replaced (without it: the one of this program).
        #[arg(long, value_name = "DIR")]
        into: Option<PathBuf>,
        /// Go back to the version before the last update.
        #[arg(long)]
        back: bool,
        /// Carry out exactly the plan that was shown, by its code.
        #[arg(long, value_name = "CODE", conflicts_with = "yes")]
        plan: Option<String>,
        /// Do not ask: for a job that nobody watches.
        #[arg(long)]
        yes: bool,
        #[arg(long, hide = true)]
        log: Option<PathBuf>,
        #[arg(long, hide = true)]
        in_job: bool,
        #[arg(long, hide = true, requires = "log")]
        between: bool,
    },
    /// Packs: a made-up world, its personas and its rooms, for others to put into their own folder.
    /// (`seogo export` and `seogo import` move memories.)
    Pack {
        #[command(subcommand)]
        cmd: PackCmd,
    },
    /// A backup of this folder for yourself: one zip with its texts, pictures and memories, outside of
    /// the folder. Not to be given away (for others: `seogo pack export`).
    ///
    /// It has the rules and the settings too, but no tokens and nothing of .seogo/local. Private
    /// memories are only counted; --private puts them into a file of their own, which needs a yes:
    /// the first call gives a code, and the same command with --confirm <code> makes both files.
    Backup {
        /// Only these personas, by number or name, with their memories.
        #[arg(long, value_delimiter = ',', value_name = "WHO")]
        people: Vec<String>,
        /// Only these rooms, with who is in them.
        #[arg(long, value_delimiter = ',', value_name = "ROOM")]
        room: Vec<String>,
        /// Only the world, with what is remembered of it and about you (with --private also what is private).
        #[arg(long, conflicts_with_all = ["people", "room"])]
        world_only: bool,
        /// Also the private memories, in a second file that is not encrypted.
        #[arg(long)]
        private: bool,
        /// Which pictures and files (default: all).
        #[arg(long, value_parser = ["all", "portraits", "none"])]
        pictures: Option<String>,
        /// Memories that a rule in .gitignore keeps out of git, though not those of others: do they go in? (default: the
        /// first call asks when there are some)
        #[arg(long, value_parser = ["in", "out"], value_name = "in|out")]
        hidden_memories: Option<String>,
        /// The new file, or a folder for it (default: seogo-backups in your home folder). Never inside a seogo folder.
        #[arg(long, value_name = "FILE|FOLDER")]
        to: Option<PathBuf>,
        /// The code of the call before, after a person said yes.
        #[arg(long, value_name = "CODE")]
        confirm: Option<String>,
    },
    /// Put a backup back: with --into as a new folder, with --people single personas into this folder,
    /// and a file of private memories into this folder.
    ///
    /// The first call changes nothing: it shows what would come back, asks for what is open, and gives
    /// a code. The same command with --confirm <code> does it. At a terminal it asks instead. A folder
    /// that is in use is never replaced; what is here stays unless --take names it, and
    /// `workspace_undo` takes it back.
    Restore {
        #[arg(value_name = "BACKUP")]
        from: PathBuf,
        /// The new folder. No command of its .seogo/setup.toml runs by itself.
        #[arg(long, value_name = "NEW FOLDER", conflicts_with_all = ["people", "back", "take"])]
        into: Option<PathBuf>,
        /// Personas of the backup who come back into this folder, by number or name.
        #[arg(long, value_delimiter = ',', value_name = "WHO")]
        people: Vec<String>,
        /// Whether somebody who left since comes back to work.
        #[arg(long, value_parser = ["yes", "no"])]
        back: Option<String>,
        /// A text that is another one here and becomes that of the backup, by its path, or all.
        #[arg(long, value_delimiter = ',', value_name = "PATH")]
        take: Vec<String>,
        /// The code of the call before, after a person said yes.
        #[arg(long, value_name = "CODE")]
        confirm: Option<String>,
    },
    /// What `resource_register` runs for each picture that it keeps ([`seogo::convert`]).
    #[command(name = seogo::convert::COMMAND, hide = true)]
    ConvertPicture {
        source: PathBuf,
        out: PathBuf,
        /// The file gets into git.
        #[arg(long)]
        open: bool,
        /// For a pack ([`seogo::pack`]).
        #[arg(long)]
        clean: bool,
        /// For somebody new ([`seogo::newface`]).
        #[arg(long)]
        shown: bool,
        #[arg(long)]
        most: u64,
        /// A small picture with at most this many pixels on a side.
        #[arg(long)]
        side: Option<u32>,
        /// Of that one: the square with the face, in thousandths (x,y,side).
        #[arg(long, value_delimiter = ',', num_args = 1)]
        face: Vec<u32>,
    },
    /// What the panel of personas beside the chats asks and does (`seogo setup --panel`). Prints JSON.
    Panel {
        #[command(subcommand)]
        cmd: PanelCmd,
        /// Language of what it says (default: the one of the panel).
        #[arg(long, global = true, value_parser = clap::builder::PossibleValuesParser::new(seogo::summary::text::languages()))]
        lang: Option<String>,
    },
    /// Print the OS command for autostart at login.
    Service {
        #[arg(value_parser = ["install", "uninstall"])]
        action: String,
    },
    /// Record a seogo call a client saw time out or fail (one line in
    /// the call log, see `seogo doctor`). Never takes tokens or texts.
    LogIncident {
        /// The tool that was called, e.g. workspace_check.
        #[arg(long)]
        tool: String,
        /// The room (client) that saw it.
        #[arg(long)]
        room: String,
        #[arg(long, value_parser = ["timeout", "error"])]
        kind: String,
        /// A short one-line note (no request or answer texts, no secrets).
        #[arg(long)]
        note: Option<String>,
    },
    /// Print the server URL with its token (creates it); --room issues a room token.
    Token {
        #[arg(long)]
        room: Option<String>,
    },
}

#[derive(Subcommand)]
enum PackCmd {
    /// Make a pack out of personas, rooms and the world of this folder, for others. (For yourself, with
    /// memories: `seogo backup`.)
    ///
    /// The first call makes nothing: it shows what would be in the pack and what a person should look
    /// at, asks for what is open, and gives a code. The same command with --confirm <code> writes the
    /// file. At a terminal it asks instead. No memory, rule or setting is ever in a pack; the facts
    /// about the world are, and each of them is shown.
    Export(PackExport),
    /// Look through a pack, a folder or a zip: what is wrong with it, what would be left out and
    /// which lines a person should look at. Only reads; prints JSON (exit 1 when it is refused).
    Check {
        #[arg(value_name = "FOLDER|ZIP|URL")]
        from: PathBuf,
        /// Also write everything that an AI would read into this new file, to read it yourself.
        #[arg(long, value_name = "FILE")]
        text: Option<PathBuf>,
    },
    /// Take the personas, the rooms and the world of a pack into this folder, or with --into make a
    /// new folder of them. (For memories of another program: `seogo import`.)
    ///
    /// The first call changes nothing: it shows what would come in and what a person should look at,
    /// asks for what is open, and gives a code. The same command with --confirm <code> does it. At a
    /// terminal it asks instead. `workspace_undo` takes it back.
    ///
    /// An address is one of a public repository on GitHub, or of a folder in it (.../tree/main/my-pack).
    Import {
        #[arg(value_name = "FOLDER|ZIP|URL")]
        from: PathBuf,
        /// A new folder for it, as `seogo init` makes one.
        #[arg(long, value_name = "NEW FOLDER")]
        into: Option<PathBuf>,
        #[command(flatten)]
        choice: PackChoice,
        /// A pack with a world of the same name as the one here: add its facts, or skip them.
        #[arg(long, value_parser = ["add", "skip"])]
        world: Option<String>,
        /// The code of the call before, after a person said yes.
        #[arg(long, value_name = "CODE")]
        confirm: Option<String>,
        /// For a new folder: the language of the first persona and the rules (default: that of the pack).
        #[arg(long, requires = "into")]
        lang: Option<String>,
        /// For a new folder: who may write, read-only, memory or full (default: full).
        #[arg(long, requires = "into")]
        access: Option<String>,
        /// For a new folder: where memories are, markdown or sqlite (default: markdown).
        #[arg(long, requires = "into")]
        memory: Option<String>,
    },
}

/// What is in a new pack.
#[derive(clap::Args)]
struct PackExport {
    /// Only these personas, by number or name, and the world (default: everybody who works, the rooms and the world).
    #[arg(long, value_delimiter = ',', value_name = "WHO")]
    people: Vec<String>,
    /// Only these rooms, with who is in them (or with --people), and the world.
    #[arg(long, value_delimiter = ',', value_name = "ROOM")]
    room: Vec<String>,
    /// The world alone.
    #[arg(long, conflicts_with_all = ["people", "room", "no_world"])]
    world_only: bool,
    #[arg(long)]
    no_world: bool,
    /// Pictures beside portraits and references, and every photo: ids of `resource_list`.
    #[arg(long, value_delimiter = ',', value_name = "ID")]
    photos: Vec<String>,
    /// Leave out: a persona, room:<room>, fact:<id> or picture:<id>.
    #[arg(long, value_delimiter = ',', value_name = "WHAT")]
    without: Vec<String>,
    /// A value that is missing or another one: <what>.<field>=<value>, for example sora.role=Baker,
    /// room:home.purpose="a rest", world.user="a neighbour", pictures.made=drawn. Can be given several times.
    #[arg(long, value_name = "WHAT.FIELD=VALUE")]
    set: Vec<String>,
    /// Which part of a pack is what in this folder, when seogo cannot tell: people, rooms, world,
    /// profile, notes, name, role, emoji, voice or purpose. Remembered in .seogo/pack-map.toml.
    #[arg(long, value_delimiter = ',', value_name = "PART=NAME")]
    map: Vec<String>,
    /// What people call the pack (default: its world, or its one persona).
    #[arg(long)]
    name: Option<String>,
    /// Its short name for files and programs, the same in every version (default: made of the name).
    #[arg(long)]
    id: Option<String>,
    /// One to four numbers, such as 1 or 1.2; the next one is higher (default: 1).
    #[arg(long = "pack-version", value_name = "VERSION")]
    pack_version: Option<String>,
    /// One sentence about it.
    #[arg(long)]
    summary: Option<String>,
    /// The language of its texts, such as en or ko (default: as they look).
    #[arg(long)]
    lang: Option<String>,
    /// What it suits, the best first: work, learning, play.
    #[arg(long)]
    uses: Option<String>,
    /// Who made it; a made-up name is fine.
    #[arg(long)]
    author: Option<String>,
    #[arg(long, value_name = "https://...")]
    author_url: Option<String>,
    /// What others may do with it, such as CC-BY-4.0, or ask.
    #[arg(long)]
    license: Option<String>,
    /// The new file, or a folder for it (default: seogo-packs in your home folder). Never inside a seogo folder.
    #[arg(long, value_name = "FILE|FOLDER")]
    to: Option<PathBuf>,
    /// The code of the call before, after a person said yes.
    #[arg(long, value_name = "CODE")]
    confirm: Option<String>,
}

/// What the user chose about a pack.
#[derive(clap::Args)]
struct PackChoice {
    /// Keys of personas who stay out, and of rooms as room:<key>.
    #[arg(long, value_delimiter = ',', value_name = "KEY")]
    without: Vec<String>,
    /// Another name, or a value that is missing: <key>.<field>=<value>, for example
    /// sora.name="Sora Kim" or room:home.name=Attic. Can be given several times.
    #[arg(long, value_name = "KEY.FIELD=VALUE")]
    set: Vec<String>,
}

/// The square that shows the face, as one argument.
#[derive(Clone, Debug)]
struct Square(Vec<u32>);

impl std::str::FromStr for Square {
    type Err = String;
    fn from_str(s: &str) -> Result<Square, String> {
        // (this picture needs none)
        if s == "-" {
            return Ok(Square(Vec::new()));
        }
        let all: Result<Vec<u32>, _> = s.split(',').map(|n| n.trim().parse()).collect();
        all.ok().filter(|a| a.len() == 3).map(Square).ok_or_else(|| "give x,y,side in thousandths of the width, e.g. 250,90,500".into())
    }
}

/// `face=a.svg`
fn what_and_file(s: &str) -> Result<(String, String), String> {
    let (what, file) = s.split_once('=').ok_or("give what it is for and the file, e.g. face=a.svg")?;
    Ok((what.trim().into(), file.trim().into()))
}

/// `3=smile`
fn number_and_what(s: &str) -> Result<(u32, String), String> {
    let (n, what) = s.split_once('=').ok_or("give the number of the picture and its place, e.g. 3=smile")?;
    Ok((n.trim().parse().map_err(|_| format!("{n:?} is no number of a picture"))?, what.trim().into()))
}

#[derive(Subcommand)]
enum NewfaceCmd {
    /// Begin with somebody: gives the number for the other commands.
    Start {
        /// Somebody who is in the workspace already, by their id: what they have counts, and only what is missing
        /// is made. The same again goes on with them.
        #[arg(long)]
        id: Option<String>,
        /// What they look like, in one line.
        #[arg(long, required_unless_present = "id")]
        looks: Option<String>,
        /// Where the pictures come from: the agent draws them (svg, the default), the user puts them in (own), or
        /// a program for pictures makes them (agent, with --agent).
        #[arg(long, value_parser = seogo::newface::WAYS)]
        from: Option<String>,
        /// The agent that makes the pictures, by its id, or `self`: whoever runs this has a tool for it.
        #[arg(long, value_name = "ID")]
        agent: Option<String>,
        /// How pictures of a program look.
        #[arg(long, value_parser = seogo::newface::STYLES)]
        style: Option<String>,
        /// Language of the steps (default: $SEOGO_LANG, else en).
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(seogo::guide::languages()))]
        lang: Option<String>,
        /// The room that will register: says at once when it may not.
        #[arg(long)]
        room: Option<String>,
    },
    /// Write down the person, or change the looks or the way the pictures are made.
    Set {
        number: u32,
        #[arg(long)]
        looks: Option<String>,
        #[arg(long, value_parser = seogo::newface::WAYS)]
        from: Option<String>,
        #[arg(long, value_name = "ID")]
        agent: Option<String>,
        #[arg(long, value_parser = seogo::newface::STYLES)]
        style: Option<String>,
        /// A JSON file with `fields` and `docs`, as `node_create` takes them.
        #[arg(long, value_name = "FILE")]
        person: Option<PathBuf>,
    },
    /// Take pictures in (SVG, WebP, PNG or JPEG), and get the WebP to look at and to show.
    Add {
        number: u32,
        /// What it is for and the file: face, body, scene, the name of an expression, photo (an extra one) or none
        /// (kept aside), e.g. face=a.svg.
        #[arg(required = true, value_parser = what_and_file, value_name = "WHAT=FILE")]
        pictures: Vec<(String, String)>,
        /// What it shows: once for all pictures, or once for each in their order.
        #[arg(long)]
        text: Vec<String>,
        /// The square that shows the face: x,y,side in thousandths, or - for none; once for all pictures, or once for each.
        #[arg(long, value_name = "X,Y,SIDE")]
        face: Vec<Square>,
        /// drawn, generated or photo: once for all pictures, or once for each.
        #[arg(long)]
        made: Vec<String>,
        /// Pictures of the user whose places the agent found: none counts before `place`, after a yes.
        #[arg(long)]
        suggested: bool,
        /// The number of a picture that this one corrects, before anybody was shown it: it keeps that number.
        #[arg(long, value_name = "PICTURE")]
        instead: Option<u32>,
    },
    /// After the yes to the places that were suggested. With what the user changed, e.g. 3=surprise 5=none.
    Place {
        number: u32,
        #[arg(value_parser = number_and_what, value_name = "PICTURE=WHAT")]
        changes: Vec<(u32, String)>,
        /// How all of them were made, when it was not known before: drawn, generated or photo.
        #[arg(long)]
        made: Option<String>,
    },
    /// Write the request for the program that makes the pictures: three faces, or all that is missing. It is
    /// handed over as `next` says; seogo starts nothing.
    Ask {
        number: u32,
        /// Only these: face, body, scene, the name of an expression.
        what: Vec<String>,
        /// One face after this picture, instead of three new ones.
        #[arg(long, value_name = "PICTURE")]
        like: Option<u32>,
        /// What should be different, in one line, and only about the looks.
        #[arg(long)]
        change: Option<String>,
    },
    /// Take in what came of the last request. What did not come needs --why.
    Take {
        number: u32,
        /// limit, unavailable (not there, not signed in, not paid for), refused (for what it shows), slow, failed, or
        /// cancelled: the user does not want to wait for it.
        #[arg(long, value_parser = seogo::newface::WHYS)]
        why: Option<String>,
        /// How long the limit still lasts, e.g. 4h44m.
        #[arg(long)]
        wait: Option<String>,
    },
    /// Take this one of its kind: a candidate, or an earlier try.
    Choose {
        number: u32,
        picture: u32,
        #[arg(long)]
        text: Option<String>,
        #[arg(long, value_name = "X,Y,SIDE")]
        face: Option<Square>,
    },
    /// Leave something out: face (no pictures at all), body, scene, the name of an expression, or expressions:
    /// those of the three that are not there.
    Skip {
        number: u32,
        #[arg(required = true)]
        what: Vec<String>,
    },
    /// Where one stands, with all of its pictures. Without a number: which ones there are.
    Show { number: Option<u32> },
    /// After the last yes: put the person and the pictures that count into the workspace. Broken off, the same
    /// command goes on, and writes nothing twice.
    Register {
        number: u32,
        /// Who is writing.
        #[arg(long)]
        actor: String,
        #[arg(long)]
        room: Option<String>,
        #[arg(long)]
        room_token: Option<String>,
        /// The code of the call before, when it waited for a confirmation.
        #[arg(long, value_name = "CODE")]
        confirm: Option<String>,
        /// Write without the running server.
        #[arg(long)]
        direct: bool,
        /// Longest wait for the server, in seconds, for each step.
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
    /// Delete one with all of its pictures here. What is registered stays. Shows first what would go.
    Remove {
        number: u32,
        #[arg(long, value_name = "CODE")]
        confirm: Option<String>,
    },
}

#[derive(Subcommand)]
enum PanelCmd {
    /// The personas who work now, the rooms, and how many chats each room has.
    Show,
    /// The pictures of these personas, as far as they fit into one answer.
    Faces {
        #[arg(long = "id", required = true, value_name = "ID")]
        ids: Vec<String>,
    },
    /// Call somebody in the chat of a room, and bring that chat to the front.
    Call {
        /// The number of the room ("" in a folder without rooms).
        #[arg(long)]
        room: String,
        #[arg(long = "id", required = true, value_name = "ID")]
        ids: Vec<String>,
    },
    /// Bring the chat of a room to the front. Nothing is sent.
    Open {
        #[arg(long)]
        room: String,
    },
    /// Open the page of the agent program where a person turns the panel on. When it is on
    /// already, show the panel.
    Settings,
    /// Give the connected bot the portrait of the first persona of its home room: opens the chat of
    /// the bot and says what you select there. Without a terminal it opens nothing and prints JSON.
    BotPicture,
}

#[derive(Subcommand)]
enum MemCmd {
    /// Add one fact.
    Add {
        #[arg(long, alias = "id")]
        owner: String,
        #[arg(long)]
        text: String,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        room: String,
        /// The room's token, for a room in [[permissions.rooms]] that needs
        /// it for memory writes (also read from SEOGO_ROOM_TOKEN).
        #[arg(long)]
        room_token: Option<String>,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        dry_run: bool,
        /// Seconds to wait for the owner's memory lock before giving up
        /// (a running server gets at least 10 seconds to answer).
        #[arg(long, default_value_t = 30)]
        lock_wait: u64,
        /// The number of this write (see `seogo call`).
        #[arg(long)]
        request_id: Option<String>,
        /// Write in this process even when a server runs.
        #[arg(long)]
        direct: bool,
        /// Fail instead of queuing the entry in .seogo/local/pending/ when
        /// it cannot be written now.
        #[arg(long)]
        no_queue: bool,
    },
    /// Entries `memory add` queued because they could not be written then
    /// (lists them; --apply writes them; every server start does too).
    Pending {
        #[arg(long)]
        apply: bool,
    },
    /// List entries.
    List {
        #[arg(long, alias = "id")]
        owner: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Search entries for all words of a text (or similar entries, marked so, when none has them all).
    Search {
        #[arg(long)]
        text: String,
        #[arg(long, alias = "id")]
        owner: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Convert per-owner Markdown memory files to one file per entry.
    Upgrade {
        /// Show what would change without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Weekly cleanup report (no writes).
    Review {
        #[arg(long, conflicts_with = "days")]
        since: Option<String>,
        #[arg(long)]
        days: Option<i64>,
    },
}

/// The stack of a command. The main thread has 1 MB on Windows, and 8 MB
/// elsewhere: too little there for all the options in a debug build.
const STACK: usize = 8 << 20;

fn main() {
    // before any thread: the time to die counts from the start of the program
    #[cfg(feature = "fault-injection")]
    {
        seogo::txn::fault::program();
        seogo::txn::fault::die_as_told();
    }
    let work = || match run(Cli::parse()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    };
    let command = std::thread::Builder::new().name("main".into()).stack_size(STACK).spawn(work).expect("a thread for the command");
    // (101: what a panic of the main thread exits with; its message is printed already)
    std::process::exit(command.join().unwrap_or(101));
}

/// What `seogo guide` takes. The help lists the topics; their steps are named where they are needed.
fn guide_topics() -> Vec<clap::builder::PossibleValue> {
    use clap::builder::PossibleValue;
    let steps = seogo::guide::STEPS.iter().map(|t| PossibleValue::new(*t).hide(true));
    seogo::guide::TOPICS.iter().map(|t| PossibleValue::new(*t)).chain(steps).collect()
}

fn root_of(cli_ws: &Option<PathBuf>) -> PathBuf {
    cli_ws.clone().or_else(|| std::env::var("SEOGO_WORKSPACE").ok().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
}

/// `seogo approve <code>`: a person reads the change and answers y/N in an
/// interactive terminal. Refused when stdin or stdout is not a terminal, so an
/// agent's ordinary shell tool cannot approve.
fn approve_interactive(ws: &Workspace, code: &str) -> Result<i32, String> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("seogo approve must be run by a person in an interactive terminal".into());
    }
    let p = seogo::approval::load(&ws.root, code)?;
    // everything shown comes from the agent's request: control characters
    // could hide or rewrite what the person reads
    let clean = seogo::approval::printable;
    println!("Change waiting for approval: {}", clean(&p.gate));
    println!("  targets: {}", clean(&p.targets.join(", ")));
    println!(
        "  asked by: {} in room {} at {}",
        if p.actor.is_empty() { "-".into() } else { clean(&p.actor) },
        if p.room.is_empty() { "-".into() } else { clean(&p.room) },
        clean(&p.created)
    );
    let mut truncated = false;
    for f in p.preview.as_array().into_iter().flatten() {
        println!("\n--- {} ({})", clean(f["path"].as_str().unwrap_or("")), clean(f["action"].as_str().unwrap_or("")));
        let d = f["diff"].as_str().unwrap_or("");
        truncated |= d.ends_with("(diff truncated)\n");
        print!("{}", clean(d));
    }
    if truncated {
        println!("\nWARNING: a diff above is cut short; the rest of the change is not shown. Type \"yes\" in full to approve it anyway.");
    }
    print!("\nApprove this change? [y/N] ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
    let answer = line.trim().to_lowercase();
    if !(answer == "yes" || (!truncated && answer == "y")) {
        println!("Not approved.");
        return Ok(1);
    }
    seogo::approval::approve(&ws.root, code)?;
    println!("Approved. The agent can now call again with confirm=\"{code}\" (valid once, until the approval expires).");
    Ok(0)
}

fn chosen(c: &str) -> serde_json::Value {
    match c.trim() {
        "" => serde_json::json!("none"),
        c @ ("all" | "none") => serde_json::json!(c),
        c => c.split(',').map(|n| serde_json::json!(n.trim())).collect(),
    }
}

/// `seogo rename`: what is open is asked one by one, everything is shown, and one yes
/// writes it. Without a terminal it prints what the tool answers.
fn rename(ws: &Workspace, mut r: seogo::rename::Req, code: Option<String>) -> Result<i32, String> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};
    let person = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let caller = seogo::perms::Caller { role: String::new(), room: String::new(), actor: "seogo rename".into() };
    let go = |r: &seogo::rename::Req, code: Option<&str>| {
        let o = write::Opts { caller: &caller, tool: seogo::rename::TOOL, dry_run: false, confirm: code, date: None };
        seogo::rename::rename(ws, r, &|_, _| Ok(()), &o)
    };
    let end = |mut v: serde_json::Value| {
        seogo::rename::shorten(&mut v);
        print(&v);
        Ok(if v["ok"] == false { 1 } else { 0 })
    };
    if !person || code.is_some() {
        return end(go(&r, code.as_deref())?);
    }
    let ask = |q: &str| -> Result<Option<String>, String> {
        print!("{q}");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        let n = std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
        Ok((n > 0).then(|| line.trim().to_string()))
    };
    loop {
        let v = go(&r, None)?;
        if v["ok"] == true {
            return end(v);
        }
        let mut asked = false;
        for (c, shown) in r.changes.iter_mut().zip(v["changes"].as_array().into_iter().flatten()) {
            if v["needs"].is_null() {
                break;
            }
            let who = format!("{} {}", shown["id"].as_str().unwrap_or(""), shown["name"]["after"].as_str().unwrap_or(""));
            if shown["slug"]["after"].is_null()
                && let Some(old) = shown["slug"]["before"].as_str()
            {
                let Some(new) = ask(&format!("{who}: the name in the folder is {old:?} now. New: "))? else { return Ok(1) };
                c.slug = Some(new);
                asked = true;
                break; // the suggestions follow from it
            }
            for w in shown["words"].as_array().into_iter().flatten().filter(|w| w["state"] == "open" || w["state"] == "suggested") {
                let old = w["old"].as_str().unwrap_or("").to_string();
                let new = w["new"].as_str().unwrap_or("").to_string();
                let q = if new.is_empty() {
                    format!("{who}: {old:?} becomes (Enter leaves it as it is): ")
                } else {
                    format!("{who}: {old:?} becomes [{new}] (- leaves it as it is): ")
                };
                let Some(a) = ask(&q)? else { return Ok(1) };
                let a = if a.is_empty() { new } else { a };
                c.words.insert(old, if a.is_empty() || a == "-" { serde_json::Value::Null } else { serde_json::json!(a) });
                asked = true;
            }
        }
        if asked {
            continue;
        }
        let mut shown = v.clone();
        seogo::rename::shorten(&mut shown);
        if let Some(o) = shown.as_object_mut() {
            for k in ["files", "next", "confirmation_required", "approval"] {
                o.remove(k);
            }
        }
        println!("{}", seogo::approval::printable(&serde_json::to_string_pretty(&shown).unwrap()));
        let Some(code) = v["confirm"].as_str() else { return Ok(1) };
        if r.choose.is_none() && v["choose"]["count"].as_u64().is_some_and(|n| n > 0) {
            let Some(a) = ask("Which of the numbered places change too? (1,2 or all; Enter for none): ")? else { return Ok(1) };
            r.choose = Some(chosen(&a));
            if !a.is_empty() && a != "none" {
                continue;
            }
        }
        if !matches!(ask("Do all of this? [y/N] ")?.as_deref(), Some("y" | "Y" | "yes")) {
            println!("Nothing was changed.");
            return Ok(1);
        }
        if ws.config().is_ok_and(|c| seogo::perms::needs_confirm(&c, seogo::rename::TOOL) && c.permissions.approval != "code") {
            // the person who could approve it is the one who says yes here
            seogo::approval::approve(&ws.root, code)?;
        }
        return end(go(&r, Some(code))?);
    }
}

/// Whether somebody sits at the terminal, and how to ask them.
fn at_a_terminal() -> bool {
    use std::io::IsTerminal as _;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// The language of a text about a folder: what was asked for (`--lang`, `SEOGO_LANG`), else as
/// `seogo init` and `seogo setup` find it out: that of the folder, or of this computer when it cannot be read.
fn read_in(lang: Option<String>, ws: Option<&Workspace>) -> String {
    let set = || std::env::var("SEOGO_LANG").ok().filter(|l| !l.is_empty());
    let found = || ws.map(seogo::connect::language_here).or_else(seogo::pc::language);
    lang.or_else(set).or_else(found).unwrap_or_else(|| "en".into())
}

/// The language of a question at the terminal.
fn spoken() -> String {
    let set = std::env::var("SEOGO_LANG").ok().or_else(seogo::pc::language);
    seogo::summary::text::language(set.as_deref()).into()
}

fn ask_there(q: &str) -> Option<String> {
    use std::io::{BufRead as _, Write as _};
    print!("{q}");
    std::io::stdout().flush().ok()?;
    let mut line = String::new();
    (std::io::stdin().lock().read_line(&mut line).ok()? > 0).then_some(line)
}

/// `seogo pack export`, in this process: a server that runs saves first what it answered.
fn export_pack(ws: &Workspace, a: PackExport) -> Result<i32, String> {
    use seogo::pack::export::{Req, export};
    let mut r =
        Req { people: a.people, rooms: a.room, world_only: a.world_only, no_world: a.no_world, photos: a.photos, without: a.without, ..Default::default() };
    (r.set, r.map) = (a.set, a.map);
    let named = [
        ("pack.name", a.name),
        ("pack.id", a.id),
        ("pack.version", a.pack_version),
        ("pack.summary", a.summary),
        ("pack.language", a.lang),
        ("pack.uses", a.uses),
        ("pack.license", a.license),
        ("author.name", a.author),
        ("author.url", a.author_url),
    ];
    r.set.extend(named.into_iter().filter_map(|(k, v)| Some(format!("{k}={}", v?))));
    r.to = a.to.map(|t| std::path::absolute(&t).map_err(|e| format!("{}: {e}", t.display()))).transpose()?;
    let v = if at_a_terminal() && a.confirm.is_none() {
        let mut call = |set: &[String], code: Option<&str>| {
            if let Some(code) = code {
                // the person who could approve it is the one who said yes here
                seogo::approval::approve(&ws.root, code)?;
            }
            export(ws, &Req { set: [&r.set[..], set].concat(), confirm: code.map(Into::into), ..r.clone() })
        };
        let Some(v) = seogo::pack::person::out(&spoken(), &mut ask_there, &mut |t| println!("{t}"), &mut call)? else { return Ok(1) };
        v
    } else {
        r.confirm = a.confirm;
        export(ws, &r)?
    };
    print(&v);
    Ok(ended(&v))
}

/// `call`, with the questions of [`seogo::pack::person`] when a person is at the terminal and there
/// is no code yet. Returns the exit code, and whether it was done.
fn with_pack(choice: seogo::pack::Choice, code: Option<String>, call: seogo::pack::person::Call) -> Result<(i32, bool), String> {
    let v = if at_a_terminal() && code.is_none() {
        let Some(v) = seogo::pack::person::with(&spoken(), &mut { choice }, &mut ask_there, &mut |t| println!("{t}"), call)? else { return Ok((1, false)) };
        v
    } else {
        call(&choice, code.as_deref())?
    };
    print(&v);
    Ok((ended(&v), v["ok"] == true))
}

/// `seogo pack import --into` and `seogo init --pack`.
fn new_from_pack(r: &mut seogo::pack::new::Req) -> Result<(i32, bool), String> {
    let (choice, code) = (r.choice.clone(), r.confirm.take());
    with_pack(choice, code, &mut |choice, code| {
        (r.choice, r.confirm) = (choice.clone(), code.map(str::to_string));
        seogo::pack::new::new(r)
    })
}

/// A pack at an address is fetched first.
fn here(from: PathBuf) -> Result<PathBuf, String> {
    if seogo::pack::github::is_address(&from) { seogo::pack::github::fetch(&from) } else { Ok(from) }
}

/// How long the server may take: a large pack has many pictures to look through.
const PACK_WAIT: std::time::Duration = std::time::Duration::from_secs(600);

/// `seogo pack import`: the server that runs for the folder does it, or this process when there is
/// none.
fn import_pack(ws: &Workspace, from: PathBuf, choice: seogo::pack::Choice, code: Option<String>) -> Result<i32, String> {
    use seogo::pack::import::{Req, TOOL, import};
    // (the server is in another folder)
    let own = from.to_str().is_some_and(|f| f.starts_with(seogo::starter::FRIENDS_PACK));
    let from = if own { from } else { std::path::absolute(&from).map_err(|e| format!("{}: {e}", from.display()))? };
    let given = code.is_some();
    let mut call = |choice: &seogo::pack::Choice, code: Option<&str>| {
        let r = Req { from: from.clone(), choice: choice.clone(), confirm: code.map(str::to_string) };
        if let Some(code) = code.filter(|_| !given) {
            // the person who could approve it is the one who said yes here
            seogo::approval::approve(&ws.root, code)?;
        }
        by_server(ws, TOOL, &r)?.map_or_else(|| import(ws, &r), Ok)
    };
    Ok(with_pack(choice, code, &mut call)?.0)
}

/// The answer of the server that runs for the folder. None: there is none.
fn by_server(ws: &Workspace, tool: &str, r: &impl serde::Serialize) -> Result<Option<serde_json::Value>, String> {
    use seogo::client::{self, Reach};
    let args = serde_json::to_value(r).map_err(|e| e.to_string())?;
    let args = args.as_object().cloned().unwrap_or_default();
    match client::call(ws, tool, &args, client::Caller::Command, PACK_WAIT)? {
        Reach::NoServer => Ok(None),
        Reach::Answer { is_error: false, text, .. } => serde_json::from_str(&text).map(Some).map_err(|e| e.to_string()),
        Reach::Answer { text, version, .. } => Err(client::other_build(&version, tool, &args, &text).map_or(text.clone(), |note| format!("{text}; {note}"))),
        Reach::Refused { why, hint, .. } => Err(client::refused(&why, hint)),
        Reach::Silent { why, sent: false } => Err(format!("a server runs for this folder and does not answer ({why}); nothing was done")),
        Reach::Silent { why, .. } => Err(format!(
            "the server did not say what became of it ({why}). It may still be at work: wait a moment and run the same command without --confirm. It says who is here already"
        )),
    }
}

/// `seogo backup` and `seogo restore`: with the questions asked here when a person is at the terminal
/// and there is no code yet.
fn with_backup(code: Option<String>, last: &str, call: seogo::pack::person::Few) -> Result<i32, String> {
    let v = if at_a_terminal() && code.is_none() {
        let Some(v) = seogo::pack::person::few(&spoken(), &mut ask_there, &mut |t| println!("{t}"), last, call)? else { return Ok(1) };
        v
    } else {
        call(&Default::default(), code.as_deref())?
    };
    print(&v);
    Ok(ended(&v))
}

/// `seogo restore` into a folder that is in use: the server that runs for it does it, or this process.
fn restore_here(ws: &Workspace, r: &seogo::backup::people::Req) -> Result<i32, String> {
    use seogo::backup::people::{Req, TOOL, restore};
    let given = r.confirm.is_some();
    with_backup(r.confirm.clone(), "bring", &mut |answers, code| {
        let r = Req { back: answers.values().next().map(|a| a == "yes").or(r.back), confirm: code.map(Into::into), ..r.clone() };
        if let Some(code) = code.filter(|_| !given) {
            seogo::approval::approve(&ws.root, code)?;
        }
        by_server(ws, TOOL, &r)?.map_or_else(|| restore(ws, &r), Ok)
    })
}

/// The exit code of a command about a pack or a backup: 1 also when it asks something back, for then
/// nothing was made or brought, and a script that only looks at this would go on.
fn ended(v: &serde_json::Value) -> i32 {
    i32::from(v["ok"] == false || v["needs"].as_array().is_some_and(|n| !n.is_empty()))
}

fn print(v: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

fn run(cli: Cli) -> Result<i32, String> {
    let ws_arg = cli.workspace.clone();
    let cfg_arg = cli.config.clone();
    let open = |root: Option<PathBuf>| Workspace::open(&root_of(&root), cfg_arg.as_deref());
    let workspace = || {
        // a folder that is half at another commit is put right before it is read
        if let Some(why) = seogo::swap::go_on(&root_of(&ws_arg), std::time::Duration::ZERO) {
            eprintln!("seogo: {why}");
        }
        let ws = open(ws_arg.clone())?;
        if let Some(why) = seogo::moves::tidy(&ws, std::time::Duration::ZERO) {
            eprintln!("seogo: {why}");
        }
        Ok::<_, String>(ws)
    };
    match cli.command {
        None | Some(Cmd::Serve { .. }) => {}
        Some(Cmd::Sync { .. }) => seogo::writer::set_role(seogo::writer::SYNC),
        _ => seogo::writer::set_role("a seogo command"),
    }
    match cli.command.unwrap_or(Cmd::Serve { http: false, stdio: true, port: None, direct: false }) {
        Cmd::Serve { http, port, direct, .. } => {
            // before the first file is read: starting up is slow at low priority too
            seogo::priority::restore_normal();
            let mut ws = workspace()?;
            ws.hold_memory = true;
            server::run_with(ws, http, port, direct)?;
            Ok(0)
        }
        Cmd::Status => server::status(&workspace()?),
        Cmd::Token { room } => {
            let ws = workspace()?;
            let cfg = ws.config()?;
            if let Some(room) = room {
                if !cfg.permissions.rooms.iter().any(|g| g.room == room) {
                    return Err(format!("room {room} is not listed in [[permissions.rooms]]"));
                }
                let t = seogo::perms::issue_room_token(&cfg, &room)?;
                println!("{t}");
                eprintln!(
                    "room token for {room} stored in {}; give it to that room only",
                    seogo::perms::expand(cfg.permissions.room_tokens_file.as_deref().unwrap_or(""))
                );
                return Ok(0);
            }
            let token = server::load_or_create_token(&cfg.server.token_file)?;
            println!("http://127.0.0.1:{}/mcp/{token}", cfg.server.port);
            Ok(0)
        }
        Cmd::Check => {
            // always JSON, also when the workspace cannot be loaded
            let v = workspace().and_then(|ws| tools::check(&ws)).unwrap_or_else(|e| serde_json::json!({"ok": false, "errors": [e], "warnings": []}));
            print(&v);
            Ok(if v["ok"].as_bool() == Some(true) { 0 } else { 1 })
        }
        Cmd::Bundle { name, target, room, people, message, pick, have, include, format, direct, size, time, with_room_token } => {
            // project client settings (.seogo/client.toml), found from the current folder upwards
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let client = seogo::client::find(&cwd)?;
            let (cc, cdir) = client.clone().unwrap_or_default();
            let mut root = ws_arg.clone();
            if root.is_none() && std::env::var("SEOGO_WORKSPACE").is_err() {
                let w = cc.workspace.as_ref().map(|w| {
                    let p = PathBuf::from(seogo::perms::expand(w));
                    if p.is_absolute() { p } else { cdir.join(p) }
                });
                root = w.or_else(|| client.as_ref().map(|_| cdir.clone()));
            }
            let mut ws = open(root)?;
            ws.hold_memory = false;
            if size {
                let name = name.or(cc.bundle.clone()).unwrap_or_else(|| "room".into());
                let req = seogo::bundle::Request { name: &name, people: &people, include: &include, have: &have, ..Default::default() };
                print(&tools::bundle_sizes(&ws, &name, target.as_deref().or(room.as_deref()), &req)?);
                return Ok(0);
            }
            let missing = "bundle <name> <target>, or --room, or room in .seogo/client.toml";
            let (name, target) = match (name, target) {
                (Some(n), Some(t)) => (n, t),
                (Some(n), None) => (n, room.clone().or(cc.room.clone()).ok_or(missing)?),
                (None, _) => (cc.bundle.clone().unwrap_or_else(|| "room".into()), room.clone().or(cc.room.clone()).ok_or(missing)?),
            };
            let cfg = ws.config()?;
            let t = std::time::Instant::now();
            let mut source = "files";
            let mut text = None;
            // an older server would not know these and send something else
            if !direct && message.is_none() && pick.is_none() && have.is_empty() {
                let port = cc.port.unwrap_or(cfg.server.port);
                let token_file = cc.token_file.clone().unwrap_or_else(|| cfg.server.token_file.clone());
                if let Some(token) = seogo::client::read_token(&token_file) {
                    let q = seogo::client::BundleQuery { name: &name, target: &target, people: &people, include: &include };
                    if let Ok(t) = seogo::client::bundle_from_server(port, &token, &ws.root, &q) {
                        text = Some(t);
                        source = "server";
                    }
                }
            }
            let mut text = match text {
                Some(t) => t,
                None => {
                    let req = seogo::bundle::Request { name: &name, target: &target, people: &people, include: &include, have: &have, ..Default::default() };
                    let ask = seogo::speaker::Ask { message: message.as_deref(), pick };
                    tools::bundle_chosen(&ws, &req, &ask)?.text
                }
            };
            if time {
                eprintln!("{source}: {} ms, {} bytes", t.elapsed().as_millis(), text.len());
            }
            if with_room_token
                && let Some(f) = &cc.room_token_file
                && let Some(tok) = seogo::client::read_token(f)
            {
                text.push_str(&format!("\n<!-- seogo room: {target}; room_token: {tok} -->\n"));
            }
            if format == "json" {
                println!("{}", serde_json::to_string(&serde_json::json!({"name": name, "target": target, "text": text})).unwrap());
            } else {
                print!("{text}");
            }
            Ok(0)
        }
        Cmd::Call { tool, json, request_id, direct, wait } => {
            let raw = if json == "-" {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
                s
            } else {
                json
            };
            let args: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("--json: {e}"))?;
            let serde_json::Value::Object(args) = args else {
                return Err("--json must be a JSON object".into());
            };
            let mut ws = workspace()?;
            ws.hold_memory = false;
            let (is_err, text) = cli::call(ws, &tool, args, request_id, direct, std::time::Duration::from_secs(wait.min(seogo::client::MAX_WAIT)))?;
            // the tool's text exactly (a bundle ends with its own newline)
            if text.ends_with('\n') {
                print!("{text}");
            } else {
                println!("{text}");
            }
            Ok(if is_err { 1 } else { 0 })
        }
        Cmd::Get { id, ty, docs } => {
            print(&tools::get(&workspace()?, &id, ty.as_deref(), &[], &docs)?);
            Ok(0)
        }
        Cmd::Query { ty, filter, fields, limit } => {
            let f = filter.map(|f| serde_json::from_str::<serde_json::Value>(&f).map_err(|e| format!("--filter: {e}"))).transpose()?;
            print(&tools::query(&workspace()?, &ty, f.as_ref(), &fields, limit)?);
            Ok(0)
        }
        Cmd::Search { text, ty, limit } => {
            print(&tools::search(&workspace()?, &text.join(" "), ty.as_deref(), None, limit)?);
            Ok(0)
        }
        Cmd::Aliases { ty } => {
            let ws = workspace()?;
            let s = ws.snapshot()?;
            let mut out: Vec<String> = Vec::new();
            for n in &s.graph.nodes {
                if ty.as_ref().is_some_and(|t| t != &n.ty) {
                    continue;
                }
                let Some(def) = s.cfg.types.iter().find(|x| x.name == n.ty) else { continue };
                for f in &def.aliases {
                    if let Some(v) = n.get(f) {
                        out.push(util::value_str(&v));
                    }
                }
            }
            out.sort();
            out.dedup();
            for o in out.iter().filter(|o| o.chars().count() >= 2) {
                println!("{o}");
            }
            Ok(0)
        }
        Cmd::Import { dry_run, owner, file } => {
            let report = migrate::import(&workspace()?, owner.as_deref(), file.as_deref(), dry_run)?;
            print(&report);
            Ok(if report["failed_lines"].as_array().is_some_and(|f| !f.is_empty()) { 2 } else { 0 })
        }
        Cmd::Export { to, private_only, merge, force, dry_run } => {
            let r = migrate::export(&workspace()?, &to, merge, force, dry_run, private_only)?;
            print(&r);
            Ok(if r["ok"].as_bool() == Some(false) { 1 } else { 0 })
        }
        Cmd::Migrate { from, to, merge, force, dry_run } => {
            // protected paths come from the workspace config when there is one
            let cfg = workspace().ok().and_then(|w| w.config().ok());
            let protected = cfg.as_ref().map(|c| c.settings.protected_paths.clone()).unwrap_or_default();
            let owner_type = cfg.as_ref().and_then(|c| c.memory.as_ref()).and_then(|m| (m.owner_types.len() == 1).then(|| m.owner_types[0].clone()));
            let r = migrate::migrate_typed(&from, &to, merge, force, dry_run, &protected, owner_type.as_deref())?;
            print(&r);
            Ok(if r["ok"].as_bool() == Some(false) { 1 } else { 0 })
        }
        Cmd::Memory { cmd } => {
            let ws = workspace()?;
            let v = match cmd {
                MemCmd::Add { owner, text, tags, date, room, room_token, actor, dry_run, lock_wait, no_queue, request_id, direct } => {
                    let room_token = room_token.or_else(|| std::env::var("SEOGO_ROOM_TOKEN").ok()).filter(|t| !t.is_empty());
                    let lock_wait = lock_wait.min(seogo::client::MAX_WAIT);
                    let a = cli::Add { owner, text, tags, date, room, room_token, actor, dry_run, lock_wait, no_queue, request_id, direct };
                    let (code, v) = cli::memory_add(&ws, &a)?;
                    print(&v);
                    return Ok(code);
                }
                MemCmd::Pending { apply } => {
                    if !apply {
                        print(&seogo::pending::list(&ws.root));
                        return Ok(0);
                    }
                    let r = seogo::pending::apply(&ws);
                    print(&r);
                    return Ok(if r["failed"].as_array().is_some_and(|f| !f.is_empty()) || r["busy"] == true { 1 } else { 0 });
                }
                MemCmd::List { owner, all } => {
                    let f = seogo::memory::ListFilter { status: all.then(|| "all".to_string()), ..Default::default() };
                    tools::memory_list(&ws, owner.as_deref(), &f)?
                }
                MemCmd::Search { text, owner, all } => tools::memory_search(&ws, &text, owner.as_deref(), all)?,
                MemCmd::Upgrade { dry_run } => {
                    let svc = ws.memory()?.ok_or("no [memory] store is configured")?;
                    if svc.read_only {
                        return Err("the memory store is read-only".into());
                    }
                    let _lock = (!dry_run).then(|| ws.write_lock()).transpose()?;
                    svc.backend.upgrade(dry_run)?
                }
                MemCmd::Review { since, days } => migrate::review(&ws, since.as_deref(), days.unwrap_or(7))?,
            };
            print(&v);
            Ok(0)
        }
        Cmd::Approve { code, list } => {
            let ws = workspace()?;
            match code.filter(|_| !list) {
                Some(code) => approve_interactive(&ws, &code),
                None => {
                    let v: Vec<_> = seogo::approval::list(&ws.root)
                        .into_iter()
                        .map(|p| serde_json::json!({"confirm": p.confirm, "gate": p.gate, "targets": p.targets, "room": p.room, "actor": p.actor, "created": p.created, "approved": p.approved_at.is_some()}))
                        .collect();
                    print(&serde_json::json!({"pending": v}));
                    Ok(0)
                }
            }
        }
        Cmd::Rename { id, left: true, .. } => {
            print(&seogo::rename::left(&workspace()?, &id.unwrap_or_default())?);
            Ok(0)
        }
        Cmd::Rename { id, name, slug, word, from, choose, skip, past, memory, old_pcs, left: _, confirm } => {
            let changes = match from {
                Some(f) => {
                    let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", f.display()))?;
                    let list = if v.is_array() { v } else { v["changes"].clone() };
                    serde_json::from_value(list).map_err(|e| format!("{}: {e}", f.display()))?
                }
                None => {
                    let words = word.iter().map(|w| {
                        let (old, new) = w.split_once('=').ok_or_else(|| format!("--word {w:?}: write old=new"))?;
                        Ok((old.trim().to_string(), if new.trim().is_empty() { serde_json::Value::Null } else { serde_json::json!(new.trim()) }))
                    });
                    let words = words.collect::<Result<_, String>>()?;
                    vec![seogo::rename::Change { id: id.unwrap_or_default(), name, slug, words, ..Default::default() }]
                }
            };
            let choose = choose.map(|c| chosen(&c));
            let r = seogo::rename::Req { changes, choose, skip, past, scope: memory.then(|| "memory".into()), old_pcs, offset: 0 };
            rename(&workspace()?, r, confirm)
        }
        Cmd::Commit { dry_run } => {
            let r = runs::noted(&root_of(&ws_arg), "commit", dry_run, None, || write::commit(&workspace()?, dry_run))?;
            print(&r);
            Ok(if r["ok"].as_bool() == Some(false) { 1 } else { 0 })
        }
        Cmd::Flush { stop, accept_loss } => {
            let r = seogo::saver::flush_command(&workspace()?, stop, accept_loss)?;
            print(&r);
            Ok(if r["ok"] == true { 0 } else { 1 })
        }
        Cmd::Sync { receive: true, .. } => {
            let r = seogo::receive::receive(&workspace()?)?;
            print(&r);
            Ok(if r["ok"] == true { 0 } else { 1 })
        }
        Cmd::Sync { dry_run, push, yes, plan, .. } => {
            let r = runs::noted(&root_of(&ws_arg), "sync", dry_run, Some(push), || {
                let ws = workspace()?;
                let mut r = seogo::sync::sync(&ws, dry_run)?;
                let ok = r["ok"] == true;
                if ok
                    && push
                    && !dry_run
                    && let Some(code) = &plan
                {
                    seogo::sync::push_shown(&ws, &mut r, code);
                } else if ok && push && !dry_run && r["outgoing"].as_u64().unwrap_or(0) > 0 {
                    let how = "a scheduled job passes --yes; in a chat show `push_plan`, then pass --plan with its code";
                    let go = yes || confirm(&format!("push {} commit(s) to {}?", r["outgoing"], r["upstream"].as_str().unwrap_or("upstream")), how)?;
                    if go {
                        seogo::sync::push_into(&ws, &mut r);
                    } else {
                        r["push"] = serde_json::json!({"pushed": false, "note": "not confirmed"});
                    }
                }
                Ok(r)
            })?;
            print(&r);
            // (`ok` is about the commits and the push)
            Ok(if r["ok"] == true && r["mirror"]["error"].is_null() { 0 } else { 1 })
        }
        Cmd::Summary { date, days, needs_look, lang, format } => {
            let root = root_of(&ws_arg);
            let file = cfg_arg.clone().unwrap_or_else(|| root.join("seogo.toml"));
            if needs_look {
                let look = || {
                    let ws = workspace().map_err(|e| summary::no_settings(&root, &file, e))?;
                    let offset = ws.config().map_err(|e| summary::no_settings(&root, &file, e))?.settings.utc_offset_hours;
                    summary::to_look_at(&ws, summary::period(date.as_deref(), days, offset, util::now_secs())?)
                };
                // whoever only looks at the exit code hears of a check that does not work, too
                let v = look().unwrap_or_else(summary::cannot_look);
                if format == "json" {
                    print(&v);
                } else {
                    let lang = read_in(lang, workspace().ok().as_ref());
                    print!("{}", summary::text::to_look_at(&v, summary::text::language(Some(&lang))));
                }
                return Ok(if v["needs_look"] == false { 3 } else { 0 });
            }
            let ws = workspace().map_err(|e| summary::no_settings(&root, &file, e))?;
            let offset = ws.config().map_err(|e| summary::no_settings(&root, &file, e))?.settings.utc_offset_hours;
            let v = summary::collect(&ws, summary::period(date.as_deref(), days, offset, util::now_secs())?)?;
            if format == "json" {
                print(&v);
            } else {
                let lang = read_in(lang, Some(&ws));
                print!("{}", summary::text::markdown(&v, summary::text::language(Some(&lang))));
            }
            Ok(0)
        }
        Cmd::Hook { client, lang, bundle } => {
            if client == seogo::connect::hook_client() {
                seogo::hook::run(&lang, &bundle);
            }
            Ok(0)
        }
        Cmd::Guide { topic, lang, from: Some(from), person, home, label, speaks, doc, no_face, daily } => {
            if topic.as_deref() != Some("other-pc-role") {
                return Err("--from belongs to `seogo guide other-pc-role`".into());
            }
            let who = match &person {
                Some(name) => {
                    seogo::helper::Who::Person { name, label: label.as_deref(), speaks: speaks.as_deref(), docs: &doc, face: !no_face, daily: daily.as_deref() }
                }
                None if home => seogo::helper::Who::Nobody,
                None => seogo::helper::Who::AsItIs,
            };
            print(&seogo::helper::message(&workspace()?, lang.as_deref(), &from, &who)?);
            Ok(0)
        }
        Cmd::Guide { topic, lang, .. } => {
            print!("{}", seogo::guide::guide(&workspace()?, topic.as_deref(), lang.as_deref())?);
            Ok(0)
        }
        Cmd::Newface { cmd } => newface(workspace()?, &|| open(ws_arg.clone()), cmd),
        Cmd::Setup {
            apply,
            yes,
            plan: code,
            recheck,
            connect,
            home_room,
            lang,
            own_text,
            open_chat,
            open_chats,
            tell_chats,
            nightly,
            nightly_at,
            weekly,
            weekly_at,
            compact_hook,
            pc_name,
            receive,
            answer_first,
            panel,
            panel_group,
            panel_picture,
            json,
        } => {
            use seogo::{connect, setup::Go};
            let ws = workspace()?;
            let say = said(lang.clone().unwrap_or_else(|| connect::language_here(&ws)), json);
            let ask = connect::Ask {
                connect,
                home_room,
                lang,
                own_text,
                open_chat,
                open_chats,
                tell_chats,
                nightly,
                nightly_at,
                weekly,
                weekly_at,
                compact_hook,
                pc_name,
                receive,
                answer_first,
                panel,
                panel_group,
                panel_picture,
                picture_later: false,
            };
            if let Some(code) = code {
                let run = |argv: &[String], timeout| connect::run(&ws.root, argv, timeout);
                let host = connect::Host::new(connect::home(), &run);
                // what is done has other words than what is planned, and the sentences are for the plan
                let plan = if say.json { None } else { Some(seogo::setup::setup_connected(&ws, Go::Plan, recheck, &ask, &host)?) };
                let r = seogo::setup::setup_connected(&ws, Go::Code(&code), recheck, &ask, &host)?;
                // (a plan that is another one now was not shown yet)
                say.show(&r, plan.as_ref().filter(|_| r["applied"] == true));
                return Ok(if r["ok"] == true { 0 } else { 1 });
            }
            let whole = apply && !yes && !ask.only_chats() && !ask.only_server();
            let (plan, r) = setup_this_pc(&ws, apply, yes, recheck, ask, &say)?;
            say.show(&r, plan.as_ref());
            if whole && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                seogo::connect::server_first(&ws, &r, Some(&say.lang)).iter().for_each(|first| eprintln!("{first}"));
            }
            if whole {
                by_a_person(&ws, &r)?;
            }
            Ok(if r["ok"] == true { 0 } else { 1 })
        }
        Cmd::Doctor { fix: true, plan: code, format, lang } => {
            use seogo::mend;
            let ws = workspace()?;
            let lang = read_in(lang, Some(&ws));
            let show = |v: &serde_json::Value| if format.as_deref() == Some("json") { print(v) } else { print!("{}", mend::fix_text(v, Some(&lang))) };
            let code = match code {
                Some(c) => c,
                None => {
                    let plan = mend::plan(&ws)?;
                    show(&plan);
                    let person = std::io::IsTerminal::is_terminal(&std::io::stdin());
                    match plan["plan"].as_str().filter(|_| person) {
                        Some(c) if confirm(&seogo::setup_text::question(Some(&lang)), "")? => c.to_string(),
                        _ => return Ok(0),
                    }
                }
            };
            let v = mend::apply(&ws, &code)?;
            show(&v);
            Ok(if v["ok"] == true { 0 } else { 1 })
        }
        Cmd::Doctor { format, lang, .. } => {
            let v = workspace()
                .map(|ws| {
                    let run = |argv: &[String], timeout| seogo::connect::run(&ws.root, argv, timeout);
                    seogo::setup::doctor_connected(&ws, &seogo::connect::Host::new(seogo::connect::home(), &run))
                })
                .unwrap_or_else(|e| serde_json::json!({"ok": false, "items": [{"check": "workspace", "code": "config", "status": "error", "detail": e}]}));
            if format.as_deref() == Some("text") {
                let ws = workspace();
                let lang = read_in(lang, ws.as_ref().ok());
                // what it cannot find out is in the items
                let plan = ws.and_then(|ws| seogo::mend::plan(&ws)).unwrap_or_default();
                print!("{}", seogo::mend::text(&v, &plan, Some(&lang)));
            } else {
                print(&v);
            }
            Ok(if v["ok"] == true { 0 } else { 1 })
        }
        Cmd::Mirror { private: Some(p), .. } => {
            print(&seogo::setup::allow_private_mirror(&workspace()?, p == "yes")?);
            Ok(0)
        }
        Cmd::Mirror { compare, dry_run, .. } => {
            let ws = workspace()?;
            let _lock = (!dry_run).then(|| ws.write_lock()).transpose()?;
            let v = seogo::setup::mirror(&ws, dry_run, compare)?;
            print(&v);
            Ok(if v["error"].is_null() { 0 } else { 1 })
        }
        Cmd::LogIncident { tool, room, kind, note } => {
            // works even when the workspace config cannot be read
            let root = root_of(&ws_arg);
            let settings = workspace().ok().and_then(|w| w.config().ok()).map(|c| c.settings.clone()).unwrap_or_default();
            let i = seogo::incident::Incident { tool: &tool, room: &room, kind: &kind, note: note.as_deref() };
            print(&seogo::incident::log(seogo::calllog::default_dir().as_deref(), &root, &i, &settings)?);
            Ok(0)
        }
        Cmd::Init {
            dir,
            preset,
            starter,
            lang,
            access,
            personal,
            world,
            world_name,
            world_facts,
            user,
            call,
            private,
            rooms,
            confirm,
            memory,
            port,
            pack,
            choice,
            pack_code,
        } => {
            let port = port.map(|p| p.to_string());
            let o = server::InitOptions {
                preset,
                starter,
                lang,
                access,
                personal,
                world,
                world_name,
                world_facts,
                user,
                call,
                private,
                rooms,
                confirm,
                memory,
                port,
            };
            let choice = seogo::pack::Choice { without: choice.without, set: choice.set, world: None };
            if pack.is_none() && choice != Default::default() {
                return Err("--without and --set are about a pack: give it with --pack".into());
            }
            let pack = pack
                .map(|from| {
                    Ok::<_, String>(seogo::pack::new::Req {
                        from: here(from)?,
                        choice,
                        options: o.clone(),
                        confirm: pack_code,
                        flag: "--pack-code",
                        ..Default::default()
                    })
                })
                .transpose()?;
            init(&ws_arg, dir, &o, pack)
        }
        Cmd::Update { in_job: true, .. } => Ok(i32::from(seogo::update::apart::in_job())),
        Cmd::Update { between: true, log: Some(log), .. } => seogo::update::apart::between(&log),
        Cmd::Update { to, from, into, back, plan, yes, log, .. } => {
            use std::io::IsTerminal;
            let person = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
            let ask = |q: &str| confirm(q, "");
            let a = seogo::update::Args { plan, to, from, into, back, yes, log };
            seogo::update::command(&a, person.then_some(&ask as &dyn Fn(&str) -> Result<bool, String>))
        }
        Cmd::Panel { cmd, lang } => {
            use seogo::{connect, panel};
            let ws = workspace()?;
            let run = |argv: &[String], timeout| connect::run(&ws.root, argv, timeout);
            let host = connect::Host::new(connect::home(), &run);
            let lang = lang.as_deref();
            let v = match cmd {
                PanelCmd::Show => panel::show(&ws, &host, lang)?,
                PanelCmd::Faces { ids } => panel::faces(&ws, &ids)?,
                PanelCmd::Call { room, ids } => panel::call::call(&ws, &host, &room, &ids, lang)?,
                PanelCmd::Open { room } => panel::call::open(&ws, &host, &room, lang)?,
                PanelCmd::Settings => panel::install::settings(&ws, &host, lang)?,
                PanelCmd::BotPicture => {
                    let person = std::io::IsTerminal::is_terminal(&std::io::stdin());
                    let v = connect::picture::command(&ws, &host, lang, person)?;
                    if person {
                        // (a path to copy, so not as JSON has it)
                        println!("{}", v["text"].as_str().unwrap_or_default());
                        return Ok(0);
                    }
                    v
                }
            };
            println!("{v}");
            Ok(0)
        }
        Cmd::Pack { cmd: PackCmd::Export(a) } => export_pack(&workspace()?, a),
        Cmd::Pack { cmd: PackCmd::Import { from, into: Some(into), choice, world, confirm, lang, access, memory } } => {
            let options = server::InitOptions { lang, access, memory, ..Default::default() };
            let choice = seogo::pack::Choice { without: choice.without, set: choice.set, world };
            let mut r = seogo::pack::new::Req { from: here(from)?, into, choice, options, confirm, flag: "--confirm" };
            Ok(new_from_pack(&mut r)?.0)
        }
        Cmd::Pack { cmd: PackCmd::Import { from, into: None, choice, world, confirm, .. } } => {
            let choice = seogo::pack::Choice { without: choice.without, set: choice.set, world };
            import_pack(&workspace()?, here(from)?, choice, confirm)
        }
        Cmd::Pack { cmd: PackCmd::Check { from, text } } => {
            let o = seogo::pack::open(&here(from)?, seogo::pack::check::Use::Import, &Default::default())?;
            let mut v = o.json();
            if let (Some(to), Some(p)) = (text, &o.pack) {
                util::write_new_file(&to, p.readable().as_bytes()).map_err(|e| format!("{}: {e}", util::display_path(&to)))?;
                v["whole_text"] = serde_json::json!(util::display_path(&to));
            }
            println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
            Ok(i32::from(o.pack.is_none()))
        }
        Cmd::Backup { people, room, world_only, private, pictures, hidden_memories, to, confirm } => {
            use seogo::backup::make::{Req, backup};
            let ws = workspace()?;
            let whole = |p: PathBuf| std::path::absolute(&p).map_err(|e| format!("{}: {e}", p.display()));
            let r = Req { people, rooms: room, world_only, private, pictures, hidden_memories, to: to.map(whole).transpose()?, confirm: None };
            let given = confirm.is_some();
            with_backup(confirm, "both", &mut |answers, code| {
                if let Some(code) = code.filter(|_| !given) {
                    seogo::approval::approve(&ws.root, code)?;
                }
                let of = |about: &str, given: &Option<String>| answers.get(about).or(given.as_ref()).cloned();
                let (pictures, hidden_memories) = (of("pictures", &r.pictures), of("hidden_memories", &r.hidden_memories));
                backup(&ws, &Req { pictures, hidden_memories, confirm: code.map(Into::into), ..r.clone() })
            })
        }
        Cmd::Restore { from, into, people, back, take, confirm } => {
            let from = std::path::absolute(&from).map_err(|e| format!("{}: {e}", from.display()))?;
            if let Some(into) = into {
                use seogo::backup::restore::{Req, restore};
                return with_backup(confirm, "folder", &mut |_, code| restore(&Req { from: from.clone(), into: into.clone(), confirm: code.map(Into::into) }));
            }
            let r = seogo::backup::people::Req { from, people, back: back.map(|b| b == "yes"), take, confirm };
            restore_here(&workspace()?, &r)
        }
        Cmd::ConvertPicture { source, out, side: Some(side), face, most, .. } => {
            let face = (!face.is_empty()).then(|| seogo::faces::square(&face, None)).transpose()?;
            seogo::convert::small_work(&source, &out, side, face, most)?;
            Ok(0)
        }
        Cmd::ConvertPicture { source, out, shown: true, most, .. } => {
            seogo::convert::shown_work(&source, &out, most)?;
            println!("{{}}");
            Ok(0)
        }
        Cmd::ConvertPicture { source, out, clean: true, most, .. } => {
            println!("{}", seogo::convert::clean_work(&source, &out, most)?);
            Ok(0)
        }
        Cmd::ConvertPicture { source, out, open, most, side: None, .. } => {
            println!("{}", seogo::convert::work(&source, &out, open, most)?);
            Ok(0)
        }
        Cmd::Service { action } => {
            server::service(&workspace()?, &action)?;
            Ok(0)
        }
    }
}

/// `seogo newface`. Ends with 1 when something of it is still left to do.
fn newface(mut ws: Workspace, again: &dyn Fn() -> Result<Workspace, String>, cmd: NewfaceCmd) -> Result<i32, String> {
    use seogo::newface::{self, About, Who};
    ws.hold_memory = false;
    let v = match cmd {
        NewfaceCmd::Start { id, looks, from, agent, style, lang, room } => {
            let lang = lang.or_else(|| std::env::var("SEOGO_LANG").ok());
            newface::start(&ws, &About { id, looks, from, agent, style, lang, person: None }, room.as_deref())?
        }
        NewfaceCmd::Set { number, looks, from, agent, style, person } => {
            newface::set(&ws, number, &About { id: None, looks, from, agent, style, lang: None, person })?
        }
        NewfaceCmd::Ask { number, what, like, change } => newface::ask(&ws, number, &what, like, change.as_deref())?,
        NewfaceCmd::Take { number, why, wait } => newface::take(&ws, number, why.as_deref(), wait.as_deref())?,
        NewfaceCmd::Add { number, pictures, text, face, made, suggested, instead } => {
            let face = face.into_iter().map(|f| f.0).collect();
            newface::add(&ws, number, &pictures, &newface::Take { text, face, made, suggested, instead })?
        }
        NewfaceCmd::Place { number, changes, made } => newface::place(&ws, number, &changes, made.as_deref())?,
        NewfaceCmd::Choose { number, picture, text, face } => newface::choose(&ws, number, picture, text.as_deref(), face.as_ref().map(|f| &f.0[..]))?,
        NewfaceCmd::Skip { number, what } => newface::skip(&ws, number, &what)?,
        NewfaceCmd::Show { number } => newface::show(&ws, number)?,
        NewfaceCmd::Register { number, actor, room, room_token, confirm, direct, wait } => {
            let who = Who { actor, room, room_token, confirm };
            let wait = std::time::Duration::from_secs(wait.min(seogo::client::MAX_WAIT));
            let mut call = |tool: &str, args| {
                // (each call reads the folder as it is then)
                let mut ws = again()?;
                ws.hold_memory = false;
                cli::call(ws, tool, args, None, direct, wait)
            };
            newface::register(&ws, number, &who, &mut call)?
        }
        NewfaceCmd::Remove { number, confirm } => newface::remove(&ws, number, confirm.as_deref())?,
    };
    print(&v);
    Ok(if v["ok"] == true || v.get("would_delete").is_some() { 0 } else { 1 })
}

/// `seogo setup`: ask what is open, show the plan, and with `apply` carry it out
/// after a yes.
fn setup_this_pc(
    ws: &Workspace,
    apply: bool,
    yes: bool,
    recheck: bool,
    mut ask: seogo::connect::Ask,
    say: &Said,
) -> Result<(Option<serde_json::Value>, serde_json::Value), String> {
    use seogo::{connect, setup::Go};
    let run = |argv: &[String], timeout| connect::run(&ws.root, argv, timeout);
    let host = connect::Host::new(connect::home(), &run);
    let person = apply && !yes && std::io::IsTerminal::is_terminal(&std::io::stdin());
    if person
        && ask.connect.is_none()
        && ask.nightly.is_none()
        && ask.weekly.is_none()
        && ask.compact_hook.is_none()
        && !ask.only_server()
        && let Some(a) = connect::questions(ws, &*ws.config()?, &host, Some(&say.lang), &mut prompt)?
    {
        ask = connect::Ask { connect: a.connect, home_room: a.home_room, lang: a.lang, nightly: a.nightly, ..ask };
    }
    if person && !ask.only_chats() && !ask.only_server() {
        let name = seogo::panel::install::question(ws, &*ws.config()?, &host, &ask, &mut prompt)?;
        ask.panel = name.or(ask.panel);
    }
    if person && ask.pc_name.is_none() && !ask.only_chats() && !ask.only_server() && seogo::pcs::to_ask(&ws.root) {
        ask.pc_name = pc_name(&ws.root, &say.lang)?;
    }
    ask.picture_later = person;
    // the plan runs nothing; the commands it lists run only after confirmation
    let plan = seogo::setup::setup_connected(ws, Go::Plan, recheck, &ask, &host)?;
    let pending = plan["actions"].as_array().is_some_and(|a| a.iter().any(|x| x["status"] == "would"));
    let go = apply
        && pending
        && (yes || {
            eprintln!("{}", say.of(&plan, None));
            confirm(&seogo::setup_text::question(Some(&say.lang)), "show the plan to the person who owns this computer, then pass --plan with its code")?
        });
    if go && (!yes || !say.json) {
        eprintln!("\n{}", seogo::setup_text::begins(&plan, Some(&say.lang)));
    }
    match plan["plan"].as_str() {
        // on the terminal the person agreed to the plan that was shown, not to what the files say by now
        Some(code) if go && !yes => {
            let done = seogo::setup::setup_connected(ws, Go::Code(code), recheck, &ask, &host)?;
            Ok((Some(plan), done))
        }
        _ if go => {
            let done = seogo::setup::setup_connected(ws, Go::Apply, recheck, &ask, &host)?;
            Ok((Some(plan), done))
        }
        _ => Ok((person.then(|| plan.clone()), plan)),
    }
}

/// How `seogo setup` answers: in words at a terminal, as JSON for programs and with `--json`.
struct Said {
    lang: String,
    json: bool,
}

fn said(lang: String, json: bool) -> Said {
    Said { lang, json: json || !std::io::IsTerminal::is_terminal(&std::io::stdout()) }
}

/// What was asked for, else the language of this PC.
fn ask_language(lang: Option<&str>) -> String {
    lang.map(String::from).or_else(seogo::pc::language).unwrap_or_else(|| "en".into())
}

impl Said {
    fn of(&self, v: &serde_json::Value, plan: Option<&serde_json::Value>) -> String {
        if self.json { serde_json::to_string_pretty(v).unwrap_or_default() } else { seogo::setup_text::text(v, plan, Some(&self.lang)) }
    }

    fn show(&self, v: &serde_json::Value, plan: Option<&serde_json::Value>) {
        // somebody who saw the plan and said no is not shown it again
        if self.json || plan.is_none() || v["plan"].is_null() || v["ok"] != true {
            println!("{}", self.of(v, plan).trim_end());
        }
        if !self.json
            && let Some(how) = seogo::setup_text::how(v, Some(&self.lang))
        {
            println!("\n{how}");
        }
    }

    fn init(&self, name: &str) -> String {
        self.init_with(name, &[])
    }

    fn init_with(&self, name: &str, values: &[(&str, String)]) -> String {
        seogo::setup_text::init(Some(&self.lang), name, values)
    }
}

/// After everything on a terminal, what only a person can do in the agent program: turn the panel
/// on, and give the bot a picture.
fn by_a_person(ws: &Workspace, done: &serde_json::Value) -> Result<(), String> {
    use seogo::connect;
    let open = done["actions"].as_array().is_some_and(|a| a.iter().any(|x| x["status"] == "would"));
    if open || !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Ok(());
    }
    let run = |argv: &[String], timeout| connect::run(&ws.root, argv, timeout);
    let host = connect::Host::new(connect::home(), &run);
    if let Some(said) = seogo::panel::install::after_setup(ws, &host, &mut prompt)? {
        eprintln!("{said}");
    }
    for said in connect::picture::after_setup(ws, &host, &mut prompt)? {
        eprintln!("{said}");
    }
    Ok(())
}

/// Ask once how the other PCs are to see this one. None: only by its number.
fn pc_name(root: &std::path::Path, lang: &str) -> Result<Option<String>, String> {
    loop {
        let line = prompt(&format!("{} ", seogo::setup_text::init(Some(lang), "pc_name", &[])))?;
        let name = line.trim();
        if name.is_empty() {
            // the end of the input is no answer
            if !line.is_empty() {
                seogo::pcs::set_name(root, "")?;
            }
            return Ok(None);
        }
        match seogo::pcs::check_name(name) {
            Ok(()) => return Ok(Some(name.to_string())),
            Err(_) => eprintln!("{}", seogo::setup_text::init(Some(lang), "pc_name_wrong", &[("n", seogo::pcs::MAX_NAME.to_string())])),
        }
    }
}

/// `seogo init [DIR]`: a new workspace, or this PC joins one. Then, with a person
/// at the terminal, `seogo setup`.
fn init(ws_arg: &Option<PathBuf>, dir: Option<PathBuf>, o: &server::InitOptions, pack: Option<seogo::pack::new::Req>) -> Result<i32, String> {
    let person = std::io::IsTerminal::is_terminal(&std::io::stdin());
    if dir.is_some() && ws_arg.is_some() {
        return Err("give the folder once: `seogo init <folder>` or `seogo --workspace <folder> init`".into());
    }
    let root = dir.clone().unwrap_or_else(|| root_of(ws_arg));
    let mut say = said(ask_language(o.lang.as_deref()), false);
    // the next commands work in the folder
    let go_there = dir.as_ref().map(|d| format!("cd \"{}\"", d.display()));
    if let Some(mut r) = pack {
        r.into = root.clone();
        let (code, done) = new_from_pack(&mut r)?;
        if !done || !person {
            return Ok(code);
        }
        // the folder has the language of the pack
        if o.lang.is_none() {
            say.lang = seogo::connect::language_here(&Workspace::open(&root, None)?);
        }
    } else if root.join("seogo.toml").exists() {
        if o.given() {
            return Err(format!(
                "{} is there already, and the options are for a new folder; to change it, edit it. `seogo init` without options sets this computer up for the folder",
                root.join("seogo.toml").display()
            ));
        }
        let ws = Workspace::open(&root, None)?;
        if o.lang.is_none() {
            say.lang = seogo::connect::language_here(&ws);
        }
        println!("{}", say.init_with("already", &[("folder", util::display_path(&ws.root))]));
        if let Some(text) = server::missing_setup(&ws)? {
            println!("{}\n\n{text}", say.init_with("no_setup", &[("file", seogo::setup::SETUP_FILE.into())]));
            if !confirm(&say.init("write_setup"), "a person runs `seogo init` in a terminal, or writes this file")? {
                println!("{}", say.init("not_written"));
                return Ok(1);
            }
            server::write_setup(&ws, &text)?;
        }
    } else {
        say.lang = server::init_interactive(&root, o)?.into();
    }
    let ws = Workspace::open(&root, None)?;
    let c = seogo::tools::check(&ws)?;
    if c["ok"] != true {
        println!("{}", say.init("has_errors"));
        print(&c);
        return Ok(1);
    }
    let empty = seogo::tools::nothing_read(&ws)?;
    for w in c["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()) {
        match empty.iter().find(|e| e.warning == w) {
            Some(e) => println!("{} {}", say.init("note"), say.init_with("nothing_read", &[("type", e.name.clone()), ("places", e.places.join(", "))])),
            None => println!("{} {w}", say.init("note")),
        }
    }
    if !person {
        println!("{}", say.init("next"));
        go_there.iter().for_each(|c| println!("  {c}"));
        println!("  seogo setup      {}", say.init("next_setup"));
        return Ok(0);
    }
    println!("\n{}", say.init("this_pc"));
    let (plan, r) = setup_this_pc(&ws, true, false, false, Default::default(), &say)?;
    let open = r["actions"].as_array().is_some_and(|a| a.iter().any(|x| x["status"] == "would"));
    if r["ok"] != true || !open {
        say.show(&r, plan.as_ref());
    }
    if r["ok"] != true || open {
        println!("\n{}", say.init(if open { "nothing_done" } else { "not_all" }));
        go_there.iter().for_each(|c| println!("  {c}"));
        println!("  seogo setup --apply");
        return Ok(if r["ok"] == true { 0 } else { 1 });
    }
    // a PC without a service manager, or `autostart = false`: only the plan said so
    use seogo::setup::ServerIs;
    let next = seogo::connect::next(&ws, Some(&say.lang));
    println!(
        "\n{}",
        match seogo::setup::server_is(&ws)? {
            ServerIs::On => format!("{} {next}", say.init("finished")),
            ServerIs::Reading => format!("{} {next}", say.init("reading")),
            ServerIs::Off if let Some(first) = seogo::connect::server_first(&ws, &r, Some(&say.lang)) => first,
            ServerIs::Off => format!("{} {next}", say.init("no_server")),
        }
    );
    let chats = r["actions"].as_array().and_then(|a| a.iter().find_map(|x| x["rooms_without_chat"].as_u64()));
    if let Some(n) = chats {
        println!("{}", say.init_with("rooms_wait", &[("n", n.to_string())]));
    }
    if let Some(c) = go_there {
        println!("{}", seogo::setup_text::init(Some(&say.lang), "go_there", &[("command", c)]));
    }
    by_a_person(&ws, &r)?;
    Ok(0)
}

/// Ask on the terminal; the end of the input is an empty answer.
fn prompt(question: &str) -> Result<String, String> {
    use std::io::{BufRead, Write};
    eprint!("{question}");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line)
}

/// Ask a yes/no question on the terminal. Without a terminal the answer is no.
/// `how`: what to do then.
fn confirm(question: &str, how: &str) -> Result<bool, String> {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        eprintln!("{question} (no terminal; {how})");
        return Ok(false);
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}
