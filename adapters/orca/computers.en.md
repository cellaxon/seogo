<!-- offer -->
When the interview is finished, and not when you had to stop, add one sentence to that last answer, only once: if the user has another computer, too, you can show how to have work done there from here (topic `other-pc`). It is an offer, not a question: do not wait for an answer.
<!-- look -->
**Work there (recommended):** this bot, this folder and seogo stay here. The user goes on talking here, and through Orca you have an agent on the other computer do the work. Nothing has to be merged.

Look first where things stand, before you answer:

1. `{command} environment list --json` lists the computers that are connected. None at all, and the user has neither said what they want nor begun before: ask only whether work should be done there or a copy of this folder should be there, and suggest the work. When one is connected or the user wants to go on, it is the work: do not ask. None, or not the one that is meant: topic `other-pc-connect`. Several: name them and ask which one, unless the user said it.
2. `{command} project setups --environment <id> --json` asks that computer. When it does not answer, go to "When it does not answer" of `other-pc-connect`, not through the connecting again.
3. It answers: look at the memories about the user (`memory_list` with the id `user`). When they say what this computer is for, and a project is there, all steps are done: say so, and ask what should be done there or whether another computer is meant (`other-pc-connect`). Else topic `other-pc-work`.

Your turn ends with the whole answer, not with a word that it will come: one or two sentences on how far it is, and the next step or question.

{rules}
<!-- rules -->
**Always:**

- One step per answer, in a few plain sentences. The user may skip a step, stop, and go on another day: ask for topic `other-pc` again then, and it shows where. Keep no note of how far you got. Until the way is finished or the user stops, offer nothing else, not the first interview either.
- **The access link is a password.** The user puts it into Orca's settings and nowhere else. Never ask for it, and never add a computer with it yourself. If it comes into the chat all the same: do not use, repeat or save it, in no command either. Say that it stands in this chat now and should not be used any more: on the computer that made it, `Settings → Remote hosts → Share this computer → Manage`, `Revoke` beside that link, then make a new one and paste it only into Orca (https://orca.dev/docs/remote-servers).
- The answers of these commands have addresses. Speak of a computer by its name; no address goes into an answer, a file or a memory.
<!-- connect -->
## Connect the other computer

The user does this, and you check it. Give the official page with it, because the buttons change: https://orca.dev/docs/remote-servers

**First answer, on the other computer:**
- Orca is installed there, up to date, and open. Both computers are in the same private network, or signed in to the same Tailscale (https://tailscale.com), which also works away from home.
- In Orca there: `Settings → Remote hosts → Share this computer`, for another device, with the Tailscale address if they use that, `Create link`. Say what it is: a password to the files and terminals of that computer, so only between computers of the user's own. It does not go into this chat.

**Second answer, when that is done, on this computer:** `Settings → Remote hosts → Add server`, paste the link there, and give it a name to say in the chat, like "laptop". Then the user tells you that it is done.

**Then check:** `{command} environment list --json`, and `{command} project setups --environment <id> --json`. It answers: say so, read topic `other-pc-work` and give its first step that is open.

### When it does not answer

Say that nothing is broken and name the one or two causes that fit best, not all. After each try, check again.
- It is off or asleep, or Orca is closed there. This is the usual one: wake it, open Orca.
- They are in different networks, or Tailscale is off on one of them.
- Windows calls the network there "public", and its firewall keeps others out: use Tailscale, or set the user's own home network to private. Never turn the firewall off and never open Orca's port to the internet.
- `incompatible_runtime`, or a command that is not known: one Orca is too old. Update both.
- `Settings → Remote hosts` here shows `Disconnected`: press `Connect`. If the link was revoked, a new one is needed.

{rules}
<!-- work -->
## Work on the other computer

Begin with the first step that is open. `<id>` is that of the computer in `{command} environment list --json`.

**1. Is it ready?** Look yourself:
- `{command} project setups --environment <id> --json`: a project with `hostId` `local`, `setupState` `ready` and `kind` `git`. A `folder` only if the user names it, and never the home folder `~`: it is no project. None: the user adds one to Orca there, best a git clone of its own on that computer.
- `{command} agent installed --environment <id> --json`: the agent programs there. None: the user installs one there.
- Whether a program is signed in there cannot be seen from here: ask that, in one sentence. Sign-ins of this computer do not count there. It needs neither seogo nor this folder.

**2. A small first job.** Offer one that only reads: an agent there says the name of the project, what it is for, and which programs are there. Say which project and program you would take, and that it opens a chat there and changes nothing. After a yes to this job ("it is signed in" is none):
- An existing workspace of that project: `{command} worktree list --environment <id> --json`. Make no new one.
- `{command} orchestration worker-start --on <id> --worktree "id:<id of the workspace>" --agent <program> --spec "Only read. Change, create, install and start nothing. Report: the name of this project, what it is for in one sentence, and which agent programs are installed here."`
- Then end your turn, the result comes to you. Show it in two or three lines. More about such jobs: `{command} skills get orchestration`.
- It fails with `agent_readiness`: the program is missing there or not signed in. The user opens it there once and signs in.

**3. From now on.** "Do this on the laptop" is enough. Both computers have to be on, with Orca open. Ask what the user has the other computer for, so that you know later which one is meant. The answer becomes a memory about the user (topic `memory`): the name of the computer and what it is for, no address, link or id.

**The other way, too?** Only when the user wants to control this computer from there, or go on with the chats of this bot there. Each can then use the files and terminals of the other, so only between computers of the user's own. The steps are those of `other-pc-connect`, with the two computers swapped.

{rules}
