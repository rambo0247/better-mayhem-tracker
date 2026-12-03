import { noticeText } from "./notice";
import "./overlay.css";

const box = document.getElementById("notice")!;
const title = document.getElementById("title")!;
const detail = document.getElementById("detail")!;

function show(fragment: string) {
  const text = noticeText(fragment);
  if (!text) return;
  title.textContent = text.title;
  detail.textContent = text.detail;
  box.dataset.tone = text.tone;
  box.hidden = false;
  // Restart the entrance, which a notice shown again while up would skip: the
  // layout read in between makes the class's removal take effect first
  box.classList.remove("enter");
  box.getBoundingClientRect();
  box.classList.add("enter");
}

declare global {
  interface Window {
    bmtNotice: (fragment: string) => void;
  }
}

// Later notices come by eval from overlay.rs; the first is in the address
window.bmtNotice = show;
show(decodeURIComponent(location.hash.slice(1)));
