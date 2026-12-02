import { useEffect, useRef, useState } from "react";
import { previewApi } from "../../lib/ipc";
import pixelBook from "../../styles/pixel-book.png";

const covers = new Map<string, string>();
const waiting: Array<() => void> = [];
let active = 0;

async function loadCover(sourceId: string, key: string) {
  if (active >= 3) await new Promise<void>(ready => waiting.push(ready));
  else active++;
  try {
    const cached = covers.get(key);
    if (cached) return cached;
    const src = await previewApi.cover(sourceId);
    if (covers.size >= 48) covers.delete(covers.keys().next().value!);
    covers.set(key, src);
    return src;
  } finally {
    const next = waiting.shift();
    if (next) next(); else active--;
  }
}

export function LibraryCover({ sourceId, version, alt }: { sourceId?: string; version?: string; alt: string }) {
  const key = JSON.stringify([sourceId, version]);
  const img = useRef<HTMLImageElement>(null);
  const [loaded, setLoaded] = useState<{key: string; src: string} | null>(null);
  useEffect(() => {
    if (!sourceId || !img.current || !previewApi.available() || covers.has(key)) return;
    let live = true;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      void loadCover(sourceId, key).then(src => {
        if (live) setLoaded({ key, src });
      }).catch(() => {});
    }, {rootMargin: "150px"});
    observer.observe(img.current);
    return () => { live = false; observer.disconnect(); };
  }, [key, sourceId]);
  const src = loaded?.key === key ? loaded.src : covers.get(key);
  return <img ref={img} src={src || pixelBook} className={src ? undefined : "cover-placeholder"} alt={src ? alt : ""} loading="lazy"/>;
}
