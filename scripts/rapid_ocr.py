import json
import sys


def load_engine():
    try:
        from rapidocr_onnxruntime import RapidOCR

        return RapidOCR()
    except Exception:
        pass

    try:
        from rapidocr import RapidOCR

        return RapidOCR()
    except Exception as exc:
        raise RuntimeError(
            "RapidOCR is not installed. Install rapidocr_onnxruntime or rapidocr."
        ) from exc


def normalize_results(raw):
    if isinstance(raw, tuple):
        raw = raw[0]
    if raw is None:
        return []

    lines = []
    for item in raw:
        if not item or len(item) < 3:
            continue
        box, text, score = item[0], item[1], item[2]
        if not text:
            continue

        xs = [float(point[0]) for point in box]
        ys = [float(point[1]) for point in box]
        lines.append(
            {
                "text": str(text).strip(),
                "confidence": float(score),
                "left": min(xs),
                "top": min(ys),
                "right": max(xs),
                "bottom": max(ys),
            }
        )
    return lines


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: rapid_ocr.py <image-path>")

    engine = load_engine()
    raw = engine(sys.argv[1])
    print(json.dumps({"lines": normalize_results(raw)}, ensure_ascii=False))


if __name__ == "__main__":
    main()
