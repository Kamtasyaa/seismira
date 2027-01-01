# Sürüm notları / Release notes

Yayımlanmış sürümlerin notları GitHub Releases sayfasındadır. Bu dosya bir
sonraki sürümün TASLAĞIDIR; yayımlarken GitHub'a aynen aktarılır.

## v0.3.4

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.3.3'ten bu yana)**
- Yüklediğiniz Vs30 zemin haritası artık sıvılaşma hesabında da kullanılır
  (önceden yalnızca sarsıntı ve hasarı değiştiriyordu). Uygulamanın kendi
  haritasında sert zemin (620 m/s üstü) olan yerlerde sıvılaşma yine
  hesaplanmaz.
- Yakınlaşınca ayrıntılı göller ve baraj gölleri (HydroLAKES, dünyada 1,4
  milyon göl) ve nehirler.
- Linux: uygulama kapanırken ara sıra oluşan çökme düzeltildi (Wayland).
- Linux: masaüstü haberleşme kitaplıklarındaki (zbus, zvariant) dört güvenlik
  açığı, düzeltilmiş sürümlere geçilerek kapatıldı.

**Changes since v0.3.3**
- A Vs30 site map you load is now also used for liquefaction (before, it only
  changed the shaking and the damage). Where the application's own map has hard
  ground (above 620 m/s), liquefaction is still not computed.
- Detailed lakes and reservoirs when zoomed in (HydroLAKES, 1.4 million lakes
  worldwide), and rivers.
- Linux: fixed an occasional crash while closing the application (Wayland).
- Linux: four security advisories in the desktop messaging libraries (zbus,
  zvariant) are fixed by moving to the patched versions.

## v0.3.3

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.3.2'den bu yana)**
- Dallanan faylar: fay izine kol eklenebilir (Fay geometrisi → "Fay izine kol
  ekle"); birden çok çizgili GeoJSON kollarıyla yüklenir. Kahramanmaraş
  senaryosunda artık depremin başladığı Narlı kolu, Ridgecrest'te yan kollar
  var. Kahramanmaraş'ta fay yakınındaki şiddetler (ilk 25 km) kayıtlara daha
  yakın; Gaziantep'te hesaplanan hasar arttı ve gözlenenin üstünde.
- Erken uyarı ağı seçimi (İleri seviye): yoğun ağ, seyrek ağ ya da sistem yok.
- Tek kollu fayların sonuçları değişmedi.

**Changes since v0.3.2**
- Branched faults: branches can be added to a fault trace (Fault geometry →
  "Add a branch to the fault"); a GeoJSON file with several lines loads with
  its branches. The Kahramanmaraş scenario now includes the Narlı splay, where
  the earthquake started, and Ridgecrest its side branches. In the
  Kahramanmaraş scenario the intensities within 25 km of the fault are closer
  to the records; the estimated damage in Gaziantep increased and is above the
  observed level.
- Early warning network (Advanced): dense network, sparse network or no system.
- Results for faults without branches are unchanged.

## v0.3.2

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.3.1-hotfix'ten bu yana)**
- Üç yeni arayüz dili: Fransızca, İtalyanca, Endonezce (Dil menüsü). Bu
  çeviriler anadili olan biri tarafından KONTROL EDİLMEDİ; hata görürseniz
  GitHub'da bildirin. Şehir ve il adları İngilizce kaynaktaki biçimiyle
  görünür.
- Türkçe metinlerde "siz" dili; Almanca, İspanyolca, Japonca ve İngilizcede
  küçük metin düzeltmeleri.
- Veri kaynakları sayfasına Kandilli (KOERI) deprem listesi ve kataloğu
  eklendi.
- Hesaplarda değişiklik yok.

**Changes since v0.3.1-hotfix**
- Three new interface languages: French, Italian and Indonesian (Language
  menu). These translations have NOT been checked by native speakers; please
  report mistakes on GitHub. City and province names appear as in the English
  source data.
- Small text corrections in Turkish, German, Spanish, Japanese and English.
- The Kandilli (KOERI) earthquake list and catalogue were added to the data
  sources page.
- No changes to the calculations.

## v0.3.1-hotfix

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**v0.3.1 düzeltmesi**
- Yollar: v0.3.1 kapanma olasılığını kısa yol parçalarında fazla hesaplıyordu;
  kapalı ve hastaneden kopan yol sayıları şişiyordu. Düzeltildi (İzmit 1999'da
  kopan yol 295 km'den 82 km'ye). Olasılık artık yolun uzunluğuyla orantılı.
- Sıvılaşan zemindeki her yol artık kapalı sayılmıyor; kapanma olasılığı Hazus
  oturma tablosundan geliyor.
- Yol modeli ilk kez gerçek kapanmalarla karşılaştırıldı (Kumamoto 2026, Noto
  2024). Toplamda hâlâ fazla tahmin ediyor ve hangi yolun kapanacağını iyi
  bilemiyor; tek tek yollar için tahmin olarak okunmamalı. Ayrıntı:
  docs/dogrulama.md.
- Güvenlik: serde_json güncellendi. Bozuk bir JSON dosyası ya da yanıtı
  uygulamayı çökertebiliyordu (RUSTSEC-2026-0650).

**Fixes v0.3.1**
- Roads: v0.3.1 overestimated the closure probability of short road pieces, so
  the numbers of closed roads and roads cut off from hospitals were too high.
  Fixed (İzmit 1999: cut-off roads from 295 km to 82 km). The probability is
  now in proportion to the length of the road.
- A road on liquefied ground is no longer always counted as closed; the
  probability comes from the Hazus settlement table.
- The road model was compared with real closures for the first time (Kumamoto
  2026, Noto 2024). In total it still overestimates, and it is not good at
  telling which road closes; do not read it as a forecast for single roads.
  Details: docs/dogrulama.md.
- Security: serde_json updated. A malformed JSON file or reply could crash the
  application (RUSTSEC-2026-0650).

## v0.3.1

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.3.0'dan bu yana)**
- Tsunami dalgaları: çok büyük depremlerde ilk dakikalarda görülen düz, kesik
  kenar giderildi (dalga yükseklikleri neredeyse aynı).
- Veri kaynakları sayfası ve raporun kaynak listesi Türkçe dışındaki dillerde
  artık İngilizce. AFAD olay servisi listeye eklendi.
- Yollar: 500 m'den kısa yol parçalarında sıvılaşma ve heyelan hesaba
  katılmıyordu; düzeltildi. Kapalı yol ve hastaneden kopan yol sayıları artar
  (İzmit 1999'da kopan yol 108 km'den 295 km'ye).
- Bazı kıyı şehirlerinde (ör. Derince) boş kalan hasar tahmini gösterilir.
- Yol ağı indirmesi: bağlantı takılır ya da koparsa kendiliğinden yeniden
  bağlanıp kaldığı yerden sürer; "İptal" takılı bağlantıda da çalışır.
- Rapor ve tepki spektrumu: güney ve batı koordinatları doğru yönle yazılır;
  yüzdeler seçilen dilin biçiminde.
- Bina envanteri CSV'sinde tırnaklı alanlar ve Türkçe Excel dosyaları okunur;
  birden çok dosya aynı anda bırakılabilir.
- "Sonraki olaya atla" sıvılaşma ve heyelan karelerinde de durur.

**Changes since v0.3.0**
- Tsunami waves: the straight, cut-off edge in the first minutes of very large
  earthquakes is gone (wave heights are nearly unchanged).
- The data sources page and the source list of the report are now in English
  in all languages except Turkish. The AFAD event service was added.
- Roads: liquefaction and landslides were ignored on road pieces shorter than
  500 m; fixed. The numbers of closed roads and roads cut off from hospitals
  go up (İzmit 1999: cut-off roads from 108 km to 295 km).
- The damage estimate that was missing for some coastal cities (e.g. Derince)
  is shown.
- Road network download: a stalled or dropped connection is reopened and
  resumed by itself; "Cancel" also works on a stalled connection.
- Report and response spectrum: southern and western coordinates get the right
  direction; percentages follow the selected language.
- Building inventory CSV: quoted fields and files saved by Turkish Excel are
  read; several files can be dropped at once.
- "Skip to next event" also stops at liquefaction and landslide squares.

## v0.3.0

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.2.0'dan bu yana)**

Yeni özellikler
- Tsunami dalgaları: dalganın denizde yayılışı haritada görünür (Görünüm →
  Tsunami dalgaları). Doğrusal uzun dalga denklemleri (IOC Kılavuzu 35) ekran
  kartında çözülür. Kaba bir modeldir, kıyıdaki yükseklik için geçerli
  değildir; Tōhoku ve Maule'de DART şamandıralarıyla karşılaştırması
  docs/dogrulama.md'dedir.
- Simülasyonu hareketli GIF olarak kaydetme (Görünüm → Simülasyonu kaydet).
  Bilgisayarda ffmpeg kuruluysa MP4 de seçilebilir.
- Gerçek depremler listesine AFAD kaynağı (son 30 gün).

İyileştirmeler
- Büyük depremlerde yol katmanı haritayı yavaşlatmaz (Tōhoku'da bir karenin
  hazırlanması 45 ms'den 11–15 ms'ye indi).
- Harita düğme, klavye ve bildirim tıklamasında sıçramadan, yumuşak hareket
  eder ("Hareketi azalt" açıksa doğrudan geçer).
- Düğme ve kutuların görünümü yenilendi; "Başlat" belirgin.

Bilinen durum
- Windows dokunmatik ekran düzeltmesi (v0.1.9) henüz denenmedi.

**Changes since v0.2.0**

New features
- Tsunami waves: the wave spreading across the sea is shown on the map
  (View → Tsunami waves). The linear long-wave equations (IOC Manual 35) are
  solved on the graphics card. This is a rough model and not valid for heights
  at the coast; the comparison with DART buoys for Tōhoku and Maule is in
  docs/dogrulama.md (in Turkish).
- Record a simulation as an animated GIF (View → Record simulation). MP4 is
  available if ffmpeg is installed.
- AFAD (Türkiye) as a source in the list of real earthquakes (last 30 days).

Improvements
- The road layer no longer slows the map down for large earthquakes
  (preparing a frame for Tōhoku went from 45 ms to 11–15 ms).
- The map moves smoothly instead of jumping when using the buttons, the
  keyboard or a notification ("Reduce motion" switches this off).
- Refreshed look of buttons and boxes; "Start" stands out.

Known state
- The Windows touch-screen fix (v0.1.9) has not been tested yet.

## v0.2.0

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.11'den bu yana)**

Yeni özellikler
- Üç yeni arayüz dili: Almanca, İspanyolca, Japonca (Dil menüsü). Bu
  çeviriler anadili olan biri tarafından KONTROL EDİLMEDİ; hata görürseniz
  GitHub'da bildirin. Şehir ve il adları bu dillerde İngilizce kaynaktaki
  biçimiyle görünür.
- Yüksek çözünürlüklü kıyı: harita yakınlaştırıldığında kıyı çizgisi
  OpenStreetMap verisinden, üç ayrıntı düzeyinde çizilir.
- Görünüm → Tema → "Sistemi takip et": uygulama işletim sisteminin açık /
  koyu ayarını izler ve bu seçimi hatırlar. Koyu / Açık seçimi eskisi gibi
  yalnızca o oturum için geçerlidir.

İyileştirmeler
- Şehir adları açık renkli harita katmanlarının üstünde de okunur.
- Açıklama kutuları uzun metinlerde ve dar pencerede kesilmez.
- Pencereler menü çubuğunu örtmez; alçak ekranda listeler kısalır.
- Büyük sayılarda binlik ayırıcı.
- Linux (Wayland), kesirli ekran ölçeği: ilk açılışta pencere gereğinden
  küçük açılmaz.

Bilinen durum
- Windows dokunmatik ekran düzeltmesi (v0.1.9) henüz denenmedi.

**Changes since v0.1.11**

New features
- Three new interface languages: German, Spanish and Japanese (Language
  menu). These translations have NOT been checked by native speakers;
  please report mistakes on GitHub. City and province names appear as in
  the English source data.
- High-resolution coastline: when zoomed in, the coast is drawn from
  OpenStreetMap data in three levels of detail.
- View → Theme → "Follow system": the application follows the light / dark
  setting of the operating system and remembers this choice. Dark / Light
  still applies to the current session only.

Improvements
- City names stay readable on top of light map layers.
- Legends are no longer cut off with long texts or in a narrow window.
- Windows no longer cover the menu bar; lists get shorter on low screens.
- Thousands separators in large numbers.
- Linux (Wayland) with fractional scaling: the first window no longer opens
  too small.

Known state
- The Windows touch-screen fix (v0.1.9) has not been tested yet.

## v0.1.11

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.10'dan bu yana)**

Yeni özellikler
- Tüm dünya için olasılıksal tehlike haritası: Görünüm → Tehlike haritası →
  "GEM 2023.1 · tüm dünya". GEM Küresel Sismik Tehlike Haritası 2023.1'den
  kaya zeminde 50 yılda %10 aşılma olasılıklı en büyük yer ivmesi (PGA,
  475 yıl). Avrupa ve Türkiye için ESHM20 katmanları (8 şiddet ölçüsü,
  %10 ve %2) aynen duruyor; iki harita aynı menüde, aynı renk ölçeğinde.
  İmleç konumundaki değer sol altta yazar. Veri ticari olmayan lisanslıdır
  (CC BY-NC-SA 4.0) ve diğer GEM verisiyle birlikte ayrı klasörde durur.

**Changes since v0.1.10**

New features
- Probabilistic hazard map for the whole world: View → Hazard map →
  "GEM 2023.1 · whole world". Peak ground acceleration on rock with a 10%
  probability of exceedance in 50 years (475 years) from the GEM Global
  Seismic Hazard Map 2023.1. The ESHM20 layers for Europe and Türkiye
  (8 intensity measures, 10% and 2%) are unchanged; both maps share one
  menu and one colour scale. The value under the cursor is shown at the
  bottom left. The data has a non-commercial licence (CC BY-NC-SA 4.0) and
  sits in a separate folder with the other GEM data.

## v0.1.10

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.9'dan bu yana)**

İyileştirmeler
- Gözlemlerle karşılaştırma tek adımda: Veri → Gerçek depremler'de bir USGS
  depremi seçip "Yükle ve karşılaştır"a basınca deprem senaryoya aktarılır,
  simülasyon başlar ve karşılaştırma penceresi açılır. Pencere önce kısa bir
  sonuç cümlesi gösterir; istasyon ayrıntıları katlıdır.
- Ölçülmüş istasyon kaydı olmayan depremlerde (çoğunlukla açık deniz)
  "Yükle ve karşılaştır" kapalıdır ve yanında nedeni yazar.
- Kandilli kataloğu: sonuçlar bilgisayarda saklanır; aynı ya da daha dar
  bir arama (ör. aynı yıllar, daha büyük büyüklük) anında gelir. Beklerken
  geçen süre görünür, arama İptal edilebilir, "Yeniden getir" ile tazelenir.

Belgeler
- KURULUM.txt: Windows'ta çift tıklayarak açma ve açılış bekçisi anlatıldı.
- Japonya zemin verisi (J-SHIS, NIED): kullanım izni teyit edildi.

**Changes since v0.1.9**

Improvements
- Comparison with observations in one step: in Data → Real earthquakes,
  pick a USGS earthquake and press "Load and compare"; the earthquake is
  loaded as the scenario, the simulation starts and the comparison window
  opens. The window leads with a one-sentence verdict; station details are
  collapsed.
- For earthquakes without recorded station data (mostly offshore), "Load
  and compare" is disabled and the reason is shown next to it.
- Kandilli catalogue: results are stored on your computer; the same or a
  narrower search (e.g. same years, higher magnitude) returns instantly.
  While waiting, the elapsed time is shown, the search can be cancelled,
  and "Fetch again" refreshes it.

Documentation
- KURULUM.txt: opening by double-click on Windows and the start-up guard.
- Japan site data (J-SHIS, NIED): permission for use confirmed.

## v0.1.9

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.8'den bu yana)**

Yeni özellikler
- Gerçek depremler: Kandilli kataloğu ("Kandilli 1900–"): 1900'den bu yana
  Türkiye ve çevresindeki depremler, yıl aralığıyla; seçilen deprem senaryo
  olarak yüklenir (Kandilli sunucusu yavaş, sorgu yarım dakika sürebilir)
- Sağ tık menüsü: harita dışında her yerde fareyle seçilen yazıya sağ
  tıklayınca Kes / Kopyala / Yapıştır
- Linux (Wayland): dokunmatik yüzeyde sıkıştırarak yakınlaştırma

Bilimsel düzeltme
- Tsunami: Akdeniz, Marmara ve Karadeniz'deki depremlerde artık Akdeniz
  uyarı sisteminin (NEAMTWS) karar tablosu kullanılıyor. Önceden Pasifik
  ölçütüyle Mw 7,0 ve altı "tsunami için küçük" sayılıyordu; 2020 Sisam
  depreminde (gerçekte Sığacık'ı su bastı) hiçbir kıyı uyarı almıyordu.
  Modelin kıyı yüksekliği gözlemle uyumlu (3,3 m / gözlenen 3,4 m).

Düzeltmeler
- Windows: dokunmatik ekranda sıkıştırma ya da basılı tutma sonrası imleç
  kilitli kalmıyor, düğmelere basılabiliyor (Windows'ta henüz denenmedi)

**Changes since v0.1.8**

New features
- Real earthquakes: Kandilli catalogue ("Kandilli 1900–"): earthquakes in
  and around Turkey since 1900, by year range; load any as a scenario (the
  Kandilli server is slow, a query can take half a minute)
- Context menu: right-click on selected text anywhere except the map for
  Cut / Copy / Paste
- Linux (Wayland): pinch to zoom on the touchpad

Scientific fix
- Tsunami: earthquakes in the Mediterranean, Marmara and Black Sea now use
  the Mediterranean warning system (NEAMTWS) decision matrix. Previously the
  Pacific criteria treated Mw 7.0 and below as "too small"; the 2020 Samos
  earthquake (which flooded Sığacık) produced no coastal alert. Modelled
  coastal height agrees with observation (3.3 m vs. 3.4 m observed).

Fixes
- Windows: after pinching or long-pressing on a touch screen the cursor no
  longer stays locked and buttons respond (not yet tested on Windows)

## v0.1.8

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.7'den bu yana)**

Windows düzeltmeleri
- Çift tıklamayla açılış: ekran kartı sürücüsü varsayılan çizim yolunda
  çökerse, hata verirse ya da takılırsa uygulama kendiliğinden OpenGL ile
  yeniden açılır ve bunu bu sürüm için hatırlar (PowerShell ya da ortam
  değişkeni gerekmez)
- Dokunmatik yüzey (touchpad): iki parmakla serbest kaydırma (artık tek
  eksene kilitlenmiyor) ve sıkıştırarak yakınlaştırma; ilk harekette
  haritanın sıçraması giderildi

**Changes since v0.1.7**

Windows fixes
- Double-click start: if the graphics driver crashes, errors or hangs on
  the default backend, the app restarts itself with OpenGL and remembers
  this for the version (no PowerShell or environment variable needed)
- Touchpad: free two-finger panning (no longer locked to one axis) and
  pinch to zoom; the map no longer jumps on the first gesture

## v0.1.7

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.6'dan bu yana)**

Yeni özellikler
- Dört yeni hazır senaryo: 1999 Düzce, 2020 Elazığ, 2020 Sisam, 1995 Kobe
  (USGS kırılma modelleriyle; Düzce ve Kobe çok parçalı fay izi)
- Gerçek depremler penceresinde Kandilli Rasathanesi (KOERI) kaynağı:
  son 500 deprem
- Ekran görüntüsü kaydetme: Görünüm menüsü ya da F12 (~/Seismira klasörü)
- Bölge kartında tıklanan noktanın ilçesi (Türkiye; ör. "Gölcük ilçesi:
  en yüksek Shindo 6+")
- Türkiye demiryolları haritada (yakınlaşınca, sönük; Görünüm →
  Demiryolları)

İyileştirmeler ve düzeltmeler
- Başlatınca gelen ilk (kaba) sarsıntı haritası artık iri kareler halinde
  değil, yumuşak çiziliyor (yavaş bilgisayarlarda göze batıyordu)
- Çok parçalı bölgelerde yalnızca sarsıntı alanındaki parçalar boyanıyor
  (ör. Aleut adalarındaki depremde Alaska'nın tamamı boyanmıyor)

**Changes since v0.1.6**

New features
- Four new preset scenarios: 1999 Düzce, 2020 Elazığ, 2020 Samos, 1995
  Kobe (USGS rupture models; multi-segment traces for Düzce and Kobe)
- Recent earthquakes: Kandilli Observatory (KOERI) source, last 500 events
- Save a screenshot: View menu or F12 (~/Seismira folder)
- Region card shows the district of the clicked point (Türkiye)
- Türkiye railways on the map (close-up, subtle; View → Railways)

Improvements and fixes
- The first (coarse) shaking map is drawn smoothly instead of as large
  blocks (noticeable on slower computers)
- For multi-part regions only the parts inside the shaking area are
  highlighted (e.g. not all of Alaska for an Aleutian earthquake)

## v0.1.6

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive.

**Değişiklikler (v0.1.5'ten bu yana)**

- İlk kullanım turu: ilk açılışta 6 adımlık kısa tanıtım (Yardım → Kısa
  tur ile yeniden açılır)
- Klavye kısayolları (F1 ya da Yardım → Klavye kısayolları): Ctrl + Enter
  başlat, Home / End, 1–5 oynatma hızı, Ctrl + ok tuşlarıyla harita
  kaydırma; Ctrl + / − artık haritayı değil yazı boyutunu değiştirir
- Paketler küçüldü (~1,85 GB → ~0,75 GB): yol ağı (1,09 GB) artık ayrı
  dosya, GitHub'ın dosya başına 2 GiB sınırı yüzünden. Veri → Yollar ve
  hastaneye erişim penceresinde "Yol ağını indir" düğmesiyle bir kez
  indirilir (kaldığı yerden sürer, SHA256 ile doğrulanır). İnternetsiz
  kurulum için: bu sürüm sayfasındaki değil, data-v0.3.0 sürümündeki
  seismira-roads-20261129.sroad dosyası data/roads/roads.sroad olarak
  konur.
- OpenGL ile çalıştırıldığında (WGPU_BACKEND=gl) bazı Windows
  sürücülerinde harita sınırlarının uzun çizgilerle bozulması düzeltildi
- Log dosyası: kullanılan ekran kartı ve çizim arka ucu yazılır; pencere
  açılamazsa hata kaydedilir; önceki açılışın log'u seismira-onceki.log
  olarak saklanır
- Yollar: fay izini kesen tünellerde Hazus tünel eğrisi (önceden yol
  eğrisi); yöntem açıklaması Hazus el kitabının kendisinden doğrulandı

**Changes since v0.1.5**

- First-run tour: a short 6-step introduction on first launch (reopen from
  Help → Quick tour)
- Keyboard shortcuts (F1 or Help → Keyboard shortcuts): Ctrl + Enter to
  start, Home / End, 1–5 playback speed, Ctrl + arrow keys to pan the map;
  Ctrl + / − now changes the text size instead of zooming the map
- Smaller packages (~1.85 GB → ~0.75 GB): the road network (1.09 GB) is
  now a separate file because of GitHub's 2 GiB per-file limit. Download
  it once with "Download road network" in Data → Roads and hospital access
  (resumable, SHA256-verified). Offline install: put
  seismira-roads-20261129.sroad from the data-v0.3.0 release into
  data/roads/roads.sroad.
- Fixed map borders breaking into long lines with OpenGL
  (WGPU_BACKEND=gl) on some Windows drivers
- Log file: records the GPU and graphics backend, logs a failure to open
  the window, keeps the previous run's log as seismira-onceki.log
- Roads: tunnels crossing the fault trace use the Hazus tunnel curve
  (previously the road curve); method text verified against the Hazus
  manual itself

## v0.1.5

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive. **Yeni veri paketi gerekir /
requires the new data package.**

**Değişiklikler (v0.1.4'ten bu yana)**

Yeni özellikler
- Yollar ve hastaneye erişim: deprem sonrası kapanması olası yollar,
  köprüler ve tüneller (köprü ve tünel hasarı, sıvılaşma ve heyelan, fayın
  yolu kesmesi); şehirlerden en yakın hastaneye süre (önce / sonra),
  hastaneden kopan yol ağı; haritada katman, CSV ve raporda bölüm (Veri →
  Yollar ve hastaneye erişim; OpenStreetMap, ODbL; yöntem Hazus)
- Roads and hospital access: roads, bridges and tunnels likely closed after
  the earthquake (bridge and tunnel damage, liquefaction and landslides,
  surface faulting); travel time from cities to the nearest hospital
  (before / after), road network cut off from hospitals; map layer, CSV and
  report section (Data → Roads and hospital access; OpenStreetMap, ODbL;
  method Hazus)

İyileştirmeler ve düzeltmeler
- Sıvılaşma: nehir ağı tanımı Zhu vd. (2017) modelinin kaynağına
  (HydroSHEDS eşiği) uyduruldu; 2023 Kahramanmaraş'ta USGS ile fark %14 →
  %3 (aynı zemin verisiyle)
- Liquefaction: river network definition now matches the source of the Zhu
  et al. (2017) model (HydroSHEDS threshold)
- Kritik tesisler ve yollar penceresinde tıklanabilir adlarda el imleci
- Pointing-hand cursor on clickable names in the critical facilities and
  roads windows

Veri paketi data-v0.3.0 (1,82 GB): dünya yol ağı (OpenStreetMap, 29 Kasım
2026; data/roads/ + LISANS.txt) ve yeni sıvılaşma katmanı.
Data package data-v0.3.0 (1.82 GB): world road network (OpenStreetMap,
29 November 2026; data/roads/ + LISANS.txt) and the updated liquefaction
layer.

## v0.1.4

İmzasız derleme; kurulum ve ilk açılış uyarısı için arşivdeki KURULUM.txt.
Unsigned build; see KURULUM.txt in the archive. **Yeni veri paketi gerekir /
requires the new data package.**

**Değişiklikler (v0.1.3'ten bu yana)**

Yeni özellikler
- Kritik tesisler: hastane, köprü, viyadük, baraj, trafo merkezi ve doğalgaz
  hatlarında tahmini sarsıntı; türe göre özet, sıralı liste, CSV, haritada
  işaretler (Veri → Kritik tesisler; OpenStreetMap, ODbL)
- Toplu senaryo: bir fay üzerinde büyüklük aralığında çok sayıda deprem,
  ortalama ve en kötü şiddet haritası (Veri → Toplu senaryo)
- Tehlike haritası (ESHM20): 50 yılda %10 ve %2 aşılma, PGA ve spektral
  ivme; tepki spektrumu penceresinde eş tehlike spektrumu (Görünüm →
  Tehlike haritası; Avrupa ve Türkiye, CC BY 4.0)
- Dünya geneli bina hasarı: GEM bina stoku ve zafiyet modelleri artık veri
  paketinde (ayrı klasör data/gem/, CC BY-NC-SA 4.0: ticari kullanım yok;
  bu paket satılamaz)
- Yer hareketi modelleri: Akkar, Sandıkkaya ve Bommer (2014) Avrupa–Orta
  Doğu modeli ve model ağırlıkları (sağ panel)
- Gerçek depremlerde ShakeMap istasyon kayıtlarıyla karşılaştırma (Veri →
  Gözlemlerle karşılaştır) ve ShakeMap kırılma modelinden fay
- Açık tema (Görünüm → Tema)
- Veri Kaynakları sayfasındaki bağlantılar açılır

İyileştirmeler ve düzeltmeler
- Erken uyarı: açık deniz depremlerinde ilk istasyon en yakın karada (2011
  Tōhoku'da uyarı JMA kaydına yakın)
- CY14 modelinin Japonya, İtalya ve Çin ayarları
- Tsunami: büyük dalma-batma depremlerinde kıyı yüksekliği tahmini
  abartılıyordu (2011 Tōhoku hazır senaryosu ~74 m → ~41 m; gözlenen
  en yüksek ~39 m)
- Bina hasarı: "hasarsızlık sınırı" belirsizlikle birlikte uygulanır
  (sınırda yapay sıçrama yok)
- Sağ tuş / dokunmatik yüzeyde iki parmakla yakınlaştırmada imleç yerinde
  kalır, hız ayarlandı
- Açılış daha hızlı (hasar eğrileri arka planda hazırlanır)
- Harita işaretleri şehir kutularının ve açıklamaların altında

**Changes since v0.1.3**

New features
- Critical facilities: estimated shaking at hospitals, bridges, viaducts,
  dams, substations and gas pipelines; summary by type, sorted list, CSV,
  map markers (Data → Critical facilities; OpenStreetMap, ODbL)
- Batch scenarios: many earthquakes over a magnitude range on one fault,
  mean and worst-case intensity maps (Data → Batch scenarios)
- Hazard map (ESHM20): 10% and 2% in 50 years, PGA and spectral
  acceleration; uniform hazard spectra in the response spectrum window
  (View → Hazard map; Europe and Türkiye, CC BY 4.0)
- Building damage worldwide: the GEM exposure and vulnerability models are
  now in the data package (separate folder data/gem/, CC BY-NC-SA 4.0:
  non-commercial; this package must not be sold)
- Ground-motion models: Akkar, Sandıkkaya & Bommer (2014) for Europe and
  the Middle East, with model weights (right panel)
- Recent earthquakes: comparison with ShakeMap station records (Data →
  Compare with observations) and faults from the ShakeMap rupture model
- Light theme (View → Theme)
- Links in the Data Sources page open

Improvements and fixes
- Early warning: for offshore earthquakes the first station is on the
  nearest land (2011 Tōhoku close to the JMA record)
- Regional terms of the CY14 model for Japan, Italy and China
- Tsunami: coastal height estimate for large subduction earthquakes was
  exaggerated (2011 Tōhoku preset ~74 m → ~41 m; observed maximum ~39 m)
- Building damage: the "no damage limit" is applied together with the
  uncertainty (no artificial jump at the limit)
- Right-drag / two-finger zoom keeps the cursor in place, speed tuned
- Faster start-up (damage curves prepared in the background)
- Map markers drawn below city boxes and legends
