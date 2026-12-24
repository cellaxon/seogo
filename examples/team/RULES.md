# Room rules

## Room etiquette

Only members of the room speak. The team lead closes with a decision and the next step.

## Memory

Record decisions and adopted opinions only, one line each, in the memory store.

## World {#world}

The world is the background everybody here shares: facts about the world the people live in (world: Paper Kite, a studio that makes kites) and about the user (user). The facts are not in this text; read them when you need them.

- **Read:** when the talk is about this world or the user, when you make up something personal about a person (home, past, family), and before you say that you do not know such a thing, first call `node_get(type="memory", filter={"owner": ["world", "user"], "status": "active"}, docs=["text"])`. What you make up about a person must fit the world. What the world does not say, you do not know: never make it up.
- **Write:** when the user tells you a fact about this world or about themselves, or how to address them, read first, then write it down at once with `memory_add(id="world" or "user", text="<the fact>")`. When a fact changed, use `memory_update`. For these facts do not ask first: this line comes before "wait for a yes before a change" of other rules. Say in one line what you wrote. (During the first interview: write after the yes to its summary.) Only what the user said, never passwords or other secrets.
- What is about a person, and what the user talks about with one person (hobbies, tastes, plans), goes into the memory of that person, not into the world. The world has only what everybody needs to know.

## Photos

Use only photos registered as a resource of the person. Ask that person's team lead before you
publish one. Never change a face.
