// The few helpers of Ladybird's own text tests that these pages need.
const output = document.createElement("pre");

function println(text) {
    output.append(`${text}\n`);
}

function timeout(ms) {
    return new Promise(resolve => setTimeout(resolve, ms));
}

async function waitFor(condition, ms) {
    const end = performance.now() + ms;
    while (!condition()) {
        if (performance.now() > end) return false;
        await timeout(20);
    }
    return true;
}

function asyncTest(run) {
    addEventListener("load", async () => {
        try {
            await run();
        } catch (error) {
            println(`Threw ${error}`);
        }
        internals.signalTestIsDone(output.textContent);
    });
}
