// Each page takes some steps, says how they went, and goes on to the next page that the address asks for.
const failed = [];
let passed = 0;
function ok(name, value) {
    if (value) ++passed;
    else failed.push(name);
}
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const within = (promise, ms) => Promise.race([promise, wait(ms).then(() => Promise.reject(new Error("too slow")))]);
async function step(name, run, ms = 8000) {
    try {
        ok(name, await within(Promise.resolve().then(run), ms));
    } catch (error) {
        failed.push(`${name} (${error?.message ?? error})`);
    }
}
async function done(name) {
    await fetch("/report", { method: "POST", body: JSON.stringify({ name, passed, failed }) });
    const [next, ...rest] = location.hash.slice(1).split(",");
    if (next) location.href = `${next}.html#${rest}`;
}
addEventListener("error", event => failed.push(`error ${event.message} in line ${event.lineno}`));
addEventListener("unhandledrejection", event => failed.push(`rejection ${event.reason}`));
