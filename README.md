<p align="center">
  <img src="crates/rwm-app/assets/app-256.png" width="96" alt="">
</p>

<h1 align="center">Rust Windows Manager</h1>

<p align="center">
  أداة عربية خفيفة لضبط Windows وتنظيفه وحمايته، في ملف exe واحد.<br>
  لا يتغيّر شيء قبل أن تراجعه، وكل تغيير يُسجَّل ويمكن التراجع عنه.
</p>

<p align="center">
  <a href="https://apps.fsworx.com/rwm/rwm-0.6.1.exe"><b>تنزيل الإصدار 0.6.1</b></a>
  &nbsp;·&nbsp; Windows 10 و11 (64-bit)
  &nbsp;·&nbsp; 15.1 ميغابايت
  &nbsp;·&nbsp; <a href="LICENSE">MIT</a>
  &nbsp;·&nbsp; <a href="#english">English</a>
</p>

<p align="center">
  <img src="docs/screenshots/tweaks.png" width="860" alt="صفحة السرعة: تعديلان بانتظار التطبيق، والدرج العائم في الأسفل">
</p>

---

## لماذا هذا البرنامج

- **عربي من الأساس.** الواجهة مصمّمة من اليمين إلى اليسار، وليست ترجمة لواجهة إنجليزية. وكل تعديل مشروح بجملة تقول ما يفعله وما أثره.
- **بالإنجليزية أيضًا.** زر في أعلى القائمة الجانبية يبدّل الواجهة كلها إلى الإنجليزية من اليسار إلى اليمين، ويتذكّر البرنامج اختيارك.
- **لا مفاجآت.** المفاتيح لا تغيّر شيئًا فورًا. تتجمع التغييرات في درج عائم، فتراجع كل قيمة قبل الكتابة وبعدها، ثم تطبّقها مرة واحدة.
- **كل شيء يمكن التراجع عنه.** كل جلسة تطبيق تُحفظ في سجل، وزر «تراجع» يعيد القيم السابقة كما كانت بالضبط.
- **خفيف.** ملف واحد، دون تثبيت ولا خدمات تعمل في الخلفية ولا مكتبات .NET.
- **لا يرسل بياناتك.** لا قياسات استخدام ولا إعلانات. الاتصال الوحيد هو التحقق من وجود إصدار أحدث، ويمكن إيقافه.

## المميزات

### ضبط Windows
101 تعديل في سبع فئات: السرعة، ومستكشف الملفات، وشريط المهام وابدأ، والمظهر، والخصوصية، والأمان، والتحديثات. ولكل تعديل:

- **درجة أمان:** آمن، أو «متقدم»، أو «للخبراء».
- **متى يظهر أثره:** فورًا، أو بعد إعادة فتح المستكشف، أو بعد تسجيل الخروج، أو بعد إعادة التشغيل.
- **حالته الآن:** مفعّل، أو على الافتراضي في Windows، أو مضبوط على قيمة أخرى.

### ملفات تعريف جاهزة
أربعة ملفات تجمع ما تحتاجه لغرض واحد بضغطة واحدة:

- **Windows أهدأ:** دون إعلانات واقتراحات.
- **الخصوصية.**
- **الأداء والألعاب.**
- **الحاسوب المحمول.**

ويمكنك تصدير إعداداتك في ملف صغير واستيراده على جهاز آخر. وإن أعاد تحديثٌ لـ Windows تعديلًا فعّلته إلى حاله، تنبّهك الرئيسية وتعرض إعادة تطبيقه.

<p align="center">
  <img src="docs/screenshots/profiles.png" width="860" alt="ملفات التعريف الجاهزة على الرئيسية">
</p>

### أدوات النظام
- **النظام:** المعالج والذاكرة والأقراص وبطاقة الرسوم.
- **العمليات:** ما يعمل الآن واستهلاكه، مع إنهاء البرنامج المعلّق.
- **بدء التشغيل:** إيقاف البرامج التي تبدأ مع Windows دون حذفها.
- **الخدمات:** اختيار متى تبدأ كل خدمة. الخدمات الأساسية مقفلة لحمايتك.
- **المهام المجدولة:** تعطيل مهام البرامج الأخرى أو تفعيلها.
- **الأحداث:** أخطاء آخر سبعة أيام وتحذيراتها، مجمّعة حسب المصدر.

### التنظيف والمساحة
- **التنظيف:** الملفات المؤقتة، وذاكرات المتصفحات والصور المصغّرة، وملفات التحديثات، وتقارير الأخطاء، وسلة المحذوفات. مع حجم كل فئة قبل الحذف.
- **مساحة القرص:** ما يشغل كل مجلد، وأكبر الملفات.
- **الملفات المكررة:** يطابق المحتوى بايتًا ببايت، لا الاسم فقط.
- **إزالة البرامج وتطبيقات Store:** ثم البحث عما تتركه خلفها.
- **مخزن مكونات Windows (WinSxS):** تحليله وتنظيفه.

ما تحذفه من مساحة القرص والملفات المكررة يذهب إلى سلة المحذوفات، ولا يُلمس أي ملف شخصي أو مجلد نظام.

وفي الرئيسية بطاقة **«تنظيف بنقرة»**: تحسب ما يمكن حذفه بأمان، ثم تطلب موافقتك قبل الحذف.

### الإصلاح
- **فحص ملفات النظام (SFC)** و**إصلاح صورة Windows (DISM)**، مع نسبة التقدّم وما وجده كل فحص.
- **فحص القرص (CHKDSK)** وأنت تعمل، أو فحص كامل عند إعادة التشغيل إن احتاج القرص إليه.
- **إعادة ضبط الشبكة**، و**مسح ذاكرة DNS**، و**إعادة تشغيل المستكشف**، و**إعادة بناء ذاكرة الأيقونات**.
- **نقطة استعادة** بضغطة، أو تلقائيًا قبل تطبيق تغييرات تحتاج إذن المسؤول.

كلها أدوات Windows نفسها بأوامر ثابتة، ويعمل إصلاح واحد في كل مرة.

### القوائم والاختصارات
- قائمة الزر الأيمن، وقائمة Win+X، وقائمة «جديد»، و«إرسال إلى».
- اختصارات قائمة ابدأ، وأوامر نافذة التشغيل.

كل إخفاء أو حذف يمكن التراجع عنه من السجل.

### الشبكة
- بطاقات الشبكة وحركة بياناتها.
- خوادم DNS بضغطة: Cloudflare أو Google أو Quad9 أو AdGuard.
- ملف HOSTS، وشبكات Wi-Fi المحفوظة.
- البرامج المتصلة بالإنترنت الآن.

### الحماية
- **آثار نشاطك على الجهاز:** الملفات الأخيرة، والبرامج التي شغّلتها، وقوائم الانتقال، والمجلدات التي فتحتها. تعرض ما يسجّله Windows، ثم تمسحه.
- **منع برامج بعينها** من العمل.
- **إخفاء الأقراص أو منع فتحها.**
- **إخفاء صفحات من تطبيق الإعدادات.**
- **معرفة البرنامج الذي يمنعك من حذف ملف.**

<p align="center">
  <img src="docs/screenshots/protection.png" width="860" alt="صفحة الحماية: آثار النشاط (بيانات مثال)">
</p>

## كيف يحمي جهازك

<p align="center">
  <img src="docs/screenshots/review.png" width="860" alt="مراجعة التغييرات قبل تطبيقها">
</p>

- **مراجعة قبل الكتابة.** نافذة المراجعة تعرض لكل تغيير مفتاحه في الريجستري، وقيمته الحالية، والقيمة الجديدة.
- **سجل وتراجع.** كل كتابة تحفظ القيمة التي كانت قبلها، حتى لو كانت «غير موجودة». والتراجع يعيدها كما كانت.
- **صلاحيات المسؤول عند الحاجة فقط.**
  - البرنامج يعمل بصلاحيات المستخدم العادية.
  - ما يحتاج صلاحيات المسؤول يمر عبر وسيط صغير يبدأ بطلب إذن واحد من Windows.
  - الوسيط لا يقبل إلا مفاتيح موجودة في كتالوج البرنامج. فلا يستطيع أحد أن يطلب منه كتابة شيء آخر.
- **ملف واحد بأدوار متعددة.** النافذة، وسطر الأوامر، والوسيط المرفوع كلها `rwm.exe` نفسه، دون ملفات إضافية.
- **تحديث موقّع.** البرنامج موقّع رقميًا، ويتحقق من كل إصدار جديد قبل تثبيته:
  - توقيع ملف الإصدار بمفتاح البرنامج المدمج فيه.
  - حجم الملف المنزَّل وبصمته SHA-256.
  - أن رقم الإصدار أحدث من النسخة الحالية.

  أي ملف لا يطابق يُرفض، وتبقى النسخة الحالية كما هي.

## التنزيل والتشغيل

1. نزّل [`rwm-0.6.1.exe`](https://apps.fsworx.com/rwm/rwm-0.6.1.exe) وشغّله مباشرة، فهو لا يحتاج إلى تثبيت.
2. **للتثبيت:** شغّل `rwm.exe install` مرة واحدة. ينسخ البرنامج نفسه إلى `%LOCALAPPDATA%\Programs\Rust Windows Manager`، ويضيف اختصارًا في قائمة ابدأ وعلى سطح المكتب، ويظهر في «الإعدادات» ثم «التطبيقات المثبّتة». ولا يحتاج إلى صلاحيات المسؤول.
3. **للإزالة:** من «التطبيقات المثبّتة» في الإعدادات. يسأل البرنامج قبل الإزالة. التغييرات التي طبّقتها على Windows تبقى، وسجلها يبقى ما لم تختر حذفه.
4. يحفظ البرنامج سجل التغييرات في `%LOCALAPPDATA%\RustWindowsManager`.
5. **النسخة المحمولة:** ضع ملفًا فارغًا اسمه `portable` بجانب `rwm.exe`، فيُحفظ السجل في مجلد بجانبه وينتقل معه على ذاكرة USB.
6. **التحديثات:** من صفحة «عن البرنامج» بزر «تحديث البرنامج»، أو تلقائيًا مرة في اليوم.

> البرنامج موقّع بشهادة خاصة بالمطوّر لا تصدرها جهة تجارية، لذلك قد يعرض SmartScreen تحذيرًا عند أول تشغيل. أمان التحديثات لا يعتمد على ذلك، لأن البرنامج يثق بمفتاحه المدمج فقط.

## سطر الأوامر

```text
rwm list                          كل التعديلات وحالتها
rwm apply <id>... / revert <id>   تفعيل تعديلات أو إعادتها إلى الافتراضي
rwm history / undo [session]      السجل والتراجع
rwm profile apply quiet --dry-run عرض ما سيغيّره ملف تعريف دون كتابة
rwm changed                       ما أعاده شيء إلى حاله بعد أن فعّلته
rwm update [check|install]        التحقق من التحديثات وتثبيتها
rwm install / uninstall           التثبيت لحسابك والإزالة
rwm help                          كل الأوامر
```

مخرجات سطر الأوامر بالإنجليزية، لأن الطرفية لا تعرض العربية بترتيب صحيح.

## البناء من المصدر

المتطلبات: Windows 10 أو 11، و[Rust](https://rustup.rs) 1.100 أو أحدث، و[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (أداة C++).

```powershell
git clone https://github.com/Q8Xbox/Rust-Windows-Manager.git
cd Rust-Windows-Manager
cargo build --release -p rwm-app      # target\release\rwm.exe
cargo test --workspace
```

- **اختبار كل التعديلات:** `tools\sandbox\verify.ps1` يشغّل `rwm verify` داخل Windows Sandbox. يطبّق كل تعديل، ثم يتحقق منه، ثم يتراجع عنه، ثم يقارن القيم بما كانت عليه. يحتاج إلى تفعيل ميزة Windows Sandbox، ولا يلمس جهازك.
- **لقطات الشاشة دون فتح نافذة:** `cargo run -p rwm-app --features shots -- --shots <مجلد>`.

### بنية المستودع

| المجلد | المحتوى |
|---|---|
| `crates/rwm-core` | أنواع مشتركة: عناوين الريجستري، وسجل التغييرات، وبروتوكول الوسيط، وسياسة ما يُسمح بكتابته، وصيغة ملف التحديث |
| `crates/rwm-win` | كل ما يخص Windows: الريجستري، والخدمات، والمهام، والعمليات، والأقراص، والشبكة، والتنزيل والتحقق من التوقيعات |
| `crates/rwm-tweaks` | كتالوج التعديلات (`catalog/core.toml`)، وملفات التعريف، والمحرّك الذي يخطط ويطبّق ويتراجع |
| `crates/rwm-app` | البرنامج: الواجهة (Slint)، وسطر الأوامر، والوسيط المرفوع، والتحديث |
| `docs/` | دليل التصميم ولقطات الشاشة |
| `tools/` | اختبار Windows Sandbox، وسكربت نشر الإصدارات |

**التقنيات:**
- [Rust](https://www.rust-lang.org).
- [Slint](https://slint.dev) بالرسم البرمجي، أي دون WebView ولا متصفح.
- حزمة [`windows`](https://github.com/microsoft/windows-rs) من Microsoft للوصول إلى واجهات النظام.
- خط [IBM Plex Sans Arabic](https://github.com/IBM/plex).

## المطوّر

**فهد سعد الظفيري**، وحسابه على إنستغرام [@fahadsaldaferi](https://www.instagram.com/fahadsaldaferi/).

## الترخيص

مرخّص بـ [MIT](LICENSE). © 2026 فهد سعد الظفيري.

- يحق لك استعمال الشيفرة ونسخها وتعديلها ونشرها وبيعها، بشرط إبقاء نص الترخيص واسم صاحب الحقوق مع كل نسخة.
- البرنامج مقدَّم «كما هو» دون أي ضمان.
- خط IBM Plex Sans Arabic مرخّص بـ [SIL Open Font License](crates/rwm-app/ui/fonts/OFL.txt).
- Windows علامة تجارية لشركة Microsoft، والبرنامج غير تابع لها.
- عدّل إعدادات نظامك على مسؤوليتك. البرنامج يحفظ ما يغيّره لتتراجع عنه، لكنه لا يغني عن نسخة احتياطية.

---

<a id="english"></a>

## English

**Rust Windows Manager** is a lightweight, Arabic-first Windows utility for tuning, cleaning and protecting Windows 10 and 11. It ships as a single 15.1 MB executable, written in Rust with a native Slint UI.

- **Arabic and English.** The interface starts in Arabic (right to left). The button at the top of the sidebar switches the whole app to English (left to right), and the choice is remembered.

- **101 tweaks** across speed, File Explorer, taskbar and Start, appearance, privacy, security and Windows Update. Each one carries a safety level and states when it takes effect.
- **Review before apply.** Changes are staged, shown with their before and after values, and applied in one batch. Every session is journaled and can be undone exactly.
- **Ready-made profiles:** quieter Windows, privacy, performance, and laptop. You can also export and import your own. The app notices when an update turns a tweak back.
- **Tools:**
  - System information, processes, startup apps, services, scheduled tasks and the event log.
  - Junk cleaner, disk space analyzer, duplicate finder, uninstaller with leftover scan, and WinSxS cleanup.
  - Context menu, Win+X, New, Send to and Start menu editors.
  - DNS, HOSTS, Wi-Fi and connection views.
  - Activity-trace cleaner, program blocking, drive hiding, Settings page hiding, and finding which program locks a file.
  - Repair: system file check (SFC), Windows image repair (DISM), disk check (CHKDSK), network reset, DNS cache, File Explorer restart and icon cache rebuild, with restore points on demand or before applying administrator changes.
- **One-click cleanup** on Home: it measures what is safe to delete, then asks before deleting.
- **Least privilege.** The app runs as the signed-in user. Administrator writes go through a small elevated helper that accepts only targets from the built-in catalog.
- **Signed updates.** The executable is Authenticode-signed. Each update manifest must verify against the app's pinned key, and the download is checked by size and SHA-256. A release older than the running copy is never installed.

Build with `cargo build --release -p rwm-app` (Rust 1.100+, MSVC toolchain). Developer: **Fahad S. Aldhafeeri** ([@fahadsaldaferi](https://www.instagram.com/fahadsaldaferi/)). Licensed under the [MIT License](LICENSE).
