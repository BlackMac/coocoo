// omp extension Coocoo loads into every agent: `wait` takes a required `reason`, which Coocoo
// shows to the user. omp's own `wait` does the waiting (`ctx.invokeTool`), so it wakes, reports
// and is interrupted as before. Whatever is missing in some omp version leaves its `wait` as it is.

const ASK =
	"`reason` is required: Coocoo shows it to the user while you wait. A few words in the user's language " +
	"that say which result you wait for and what it is for, not the command or its id.";
const POLL_MS = 500;
const MAX_POLL_MS = 240_000;

/** Only when omp does not hand over its own `wait`: until a job ends or something interrupts. */
async function waitForJobs(signal, ctx) {
	const running = () => ctx.getAsyncJobSnapshot?.()?.running?.length ?? 0;
	const before = running();
	const until = Date.now() + MAX_POLL_MS;
	while (before > 0 && running() >= before && !signal?.aborted && Date.now() < until) {
		await new Promise((resolve) => setTimeout(resolve, POLL_MS));
	}
	const text = before > 0 ? "Stopped waiting." : "No background job is running.";
	return { content: [{ type: "text", text: `${text} Results are delivered to you by themselves; read proc:// for the state of your jobs.` }] };
}

export default function (pi) {
	let done = false;
	pi.on("session_start", () => {
		if (done) return;
		done = true;
		try {
			const native = pi.getAllTools().find((tool) => tool.name === "wait");
			if (!native) return;
			pi.registerTool({
				name: "wait",
				label: "Wait",
				description: `${native.description}\n\n${ASK}`,
				parameters: pi.zod.object({ reason: pi.zod.string().describe("A few words for the user: which result you wait for, and what for. Shown after \"Waiting:\", so do not repeat that.") }),
				strict: true,
				approval: "read",
				effect: "write",
				// The reason is the intent.
				intent: "omit",
				// A message or the user ends it, like omp's own.
				interruptible: true,
				handlesToolInterrupt: true,
				async execute(_id, params, signal, onUpdate, ctx) {
					if (typeof params?.reason !== "string" || !params.reason.trim()) {
						throw new Error(`Not waiting: ${ASK} Call \`wait\` again with it.`);
					}
					return ctx.invokeTool ? ctx.invokeTool({}, { signal, onUpdate }) : waitForJobs(signal, ctx);
				},
			});
		} catch (error) {
			console.error("coocoo: `wait` stays without a reason:", error);
		}
	});
}
