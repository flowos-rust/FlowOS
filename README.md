# Flow OS 🌊

نظام تشغيل تجريبي مكتوب من الصفر بـ Rust، بيقلع من UEFI وبيشتغل جوّا QEMU.
شكله قريب من ماك، وواجهته عربي وإنجليزي.

An experimental operating system written from scratch in Rust. It boots
from UEFI and runs in QEMU, with a Mac-inspired desktop in Arabic and English.

## شو بيشتغل / What works

- إقلاع UEFI من نواة Rust: ذاكرة محمية، جدولة، وبرامج منفصلة.
- سطح مكتب أزرق عربي/إنجليزي، شاشة إقلاع زجاجية، وقفل بكلمة سر.
- اختصارات ويندوز بمعانيها: Alt+Tab وWin+D/E/R/L/V/I وSnap وأسطح افتراضية.
- ملفات: تبويبات، بحث، نسخ/نقل، سلة مهملات، قراءة NTFS وZIP.
- متصفح بتبويبات وإضافات وHTTPS محلي — بلا JavaScript.
- صور وفيديو Motion JPEG مع صوت.
- برامج ويندوز صغيرة من صنع المشروع: نافذتين مع بعض، DLLs، خيوط،
  حافظة، سحب وإفلات، وDirect2D/Direct3D11 أساسي على المعالج.
- شبكة QEMU سلكية، صوت أساسي، وحفظ على القرص الافتراضي.

## شو ما بيشتغل لسا / What does not work yet

- برامج ويندوز الكبيرة الحقيقية (Android Studio وAdobe وUnity) ما بتشتغل.
- rustyfiles وPdfCraft أهداف مسجلة، ما اشتغلوا لسا.
- ما في كرت شاشة حقيقي ولا DirectX كامل؛ الرسم على المعالج.
- التجربة بـ QEMU بس، مش على جهاز حقيقي ولا قرص أساسي.
- ما في واي فاي ولا بلوتوث ولا بصمة وجه.
- H.264 وMP3 وJavaScript غير مدعومة.

## البنية / Layout

- `src/` — نسخة UEFI الأولى (v1).
- `kernel/src/` — النواة التجريبية اللي كبرت بعدها.
- `scripts/` — سكريبتات بناء الصورة وتشغيل QEMU.
- `docs/` — ملاحظات بالعربي عن الصورة والإصدار والإضافات.

المشروع واقف من 18 كانون الأول 2026، وهاد المستودع نسخة من حالته وقتها.
الصور والملفات الثنائية ونسخ البناء مش مرفوعة؛ الكود المصدري بس.

## 25 December 2026 — development previews

- `tools/uefi-installer/`: independent UEFI USB installer source. Tested with the previously supplied Flow image in QEMU, installing to an empty virtual NVMe disk, verifying the copy and booting without USB. **Physical hardware and Secure Boot remain unverified. Do not use a Windows/data disk.** Image generation requires the exact verified source image; the image is not included in this source tree.
- `apps/flow-archive/`: Rust desktop archive application preview, built for Windows (not yet tested on physical Windows) and engine-tested on Linux. ZIP/7z/TAR.GZ creation and ZIP/RAR/7z/TAR/TAR.GZ extraction. It is **not yet a native Flow OS application** and cannot be run inside the current kernel. RAR creation and password UI are not supported.
- `scripts/windows-trial/`: tested 512 MiB VM configuration for the supplied trial image; Windows script itself needs a Windows run. Copy into the same directory as `flow-os.img`.
- `docs/QA-2026-12-25.md`: results and limitations for testing the supplied original image, before the independent installer was built.

### Continuing the remaining PDF goals

See [remaining requirements and acceptance tests](docs/remaining-features.md). The source snapshot lacks the original sample-app generator tools. `scripts/rebuild-trial.py` provides a non-destructive way to create a newly built trial image from the verified original image and a newly compiled Rust kernel.
