import "@testing-library/jest-dom/vitest";

// jsdom exposes the element type but does not implement the browser's dialog methods.
if (!HTMLDialogElement.prototype.showModal) {
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; };
}
