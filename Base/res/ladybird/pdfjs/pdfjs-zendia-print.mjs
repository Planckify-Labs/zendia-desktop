/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Printing a PDF tab. Zendia asks with a `zendiapdfprint` event, and is answered with `zendiapdfprintpart` events: a
// picture of each page, then the document itself, so that what prints keeps its text, fonts and shapes. The user's
// view of the document does not move.

const MOST_DOCUMENT_BYTES = 192 * 1024 * 1024;

// pdf.js encrypts a document it takes from an encrypted file again, unless it puts several files together. This is the
// other file: one empty page, which goes last.
const EMPTY_PAGE =
    "%PDF-1.4\n" +
    "1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n" +
    "2 0 obj\n<</Type/Pages/Kids[3 0 R]/Count 1>>\nendobj\n" +
    "3 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<>>>>\nendobj\n" +
    "xref\n0 4\n0000000000 65535 f \n0000000009 00000 n \n0000000054 00000 n \n0000000105 00000 n \n" +
    "trailer\n<</Size 4/Root 1 0 R>>\nstartxref\n180\n%%EOF\n";

const answer = (kind, value) =>
    document.dispatchEvent(
        new CustomEvent("zendiapdfprintpart", { detail: kind + ":" + (typeof value === "string" ? value : JSON.stringify(value)) })
    );

async function pagesReady(app) {
    const deadline = Date.now() + 60000;
    while (!app?.pdfDocument || !app.pdfViewer?.pageViewsReady) {
        if (Date.now() > deadline) throw new Error("The PDF has not loaded");
        await new Promise(done => setTimeout(done, 50));
    }
}

async function drawPages(app, layers, annotations, width, height) {
    const { pdfDocument, pdfViewer } = app;
    const canvas = document.createElement("canvas");
    for (let number = 1; number <= pdfViewer.pagesCount; ++number) {
        const page = await pdfDocument.getPage(number);
        const rotation = (page.rotate + pdfViewer.pagesRotation) % 360;
        const whole = page.getViewport({ scale: 1, rotation });
        const viewport = page.getViewport({ scale: Math.min(width / whole.width, height / whole.height), rotation });
        canvas.width = Math.max(1, Math.round(viewport.width));
        canvas.height = Math.max(1, Math.round(viewport.height));
        await page.render({
            canvas,
            viewport,
            intent: "print",
            annotationMode: globalThis.pdfjsLib.AnnotationMode.ENABLE_STORAGE,
            optionalContentConfigPromise: Promise.resolve(layers),
            printAnnotationStorage: annotations,
        }).promise;
        answer("page", canvas.toDataURL("image/png"));
    }
}

// The document with what the user filled in and drew on it, and with the pages the user kept, in their order. `null`
// when only its pictures say what the pages look like.
async function writtenDocument(app) {
    const { pdfDocument, pdfThumbnailViewer } = app;
    if (pdfDocument.isPureXfa) return null;
    const rearranged = pdfThumbnailViewer?.hasStructuralChanges() ? pdfThumbnailViewer.getStructuralChanges() : null;
    let pages = rearranged ? rearranged.pageInfos : [{ document: null }];
    if (pdfDocument.annotationStorage.size > 0) {
        const { info } = await pdfDocument.getMetadata();
        // The saved file would ask for the password again, and the pages would be those of the file as it was.
        if (info.EncryptFilterName || rearranged) return null;
        pages = [{ document: await pdfDocument.saveDocument() }];
    }
    const emptyPage = Uint8Array.from(EMPTY_PAGE, character => character.charCodeAt(0));
    const bytes = await pdfDocument.extractPages([...pages, { document: emptyPage }], rearranged?.copyLevels);
    return bytes && bytes.length <= MOST_DOCUMENT_BYTES ? bytes : null;
}

document.addEventListener("zendiapdfprint", async ({ detail }) => {
    const app = window.PDFViewerApplication;
    let storage = null;
    try {
        const { width, height, wants_document: wantsDocument } = JSON.parse(detail);
        await pagesReady(app);
        // What a document's scripts do before it prints, as when pdf.js prints.
        await app.pdfScriptingManager?.dispatchWillPrint().catch(() => {});
        storage = app.pdfDocument.annotationStorage;
        // NB: Writing the document marks it as saved, and closing the tab would not ask about unsaved changes.
        storage.resetModified = () => {};
        const layers = await app.pdfDocument.getOptionalContentConfig({ intent: "print" });
        await drawPages(app, layers, storage.print, width, height);
        const bytes = wantsDocument
            ? await writtenDocument(app).catch(error => {
                  console.warn("The PDF prints as pictures:", error);
                  return null;
              })
            : null;
        if (bytes) answer("document", bytes.toBase64());
        answer("done", {
            rotation: app.pdfViewer.pagesRotation,
            layers: Array.from(layers, ([, layer]) => ({ name: layer.name ?? "", visible: layer.visible })),
        });
    } catch (error) {
        answer("error", String(error?.message ?? error));
    } finally {
        if (storage) delete storage.resetModified;
        await app?.pdfScriptingManager?.dispatchDidPrint().catch(() => {});
    }
});
