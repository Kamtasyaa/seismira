# Seismira

Dünya haritası üzerinde çalışan, eğitim ve farkındalık amaçlı, bilimsel
temelli deprem simülatörü. Haritada bir yere tıklayıp deprem tanımlarsınız
ya da hazır bir senaryo seçersiniz; P ve S dalgalarının yayılışını, şehir
ve il bazında şiddeti, erken uyarı sürelerini, tahmini bina hasarını,
sıvılaşma ve heyelan riskini ve tsunami tehlikesini canlı izlersiniz.
İnternet gerekmez.

An educational, science-based earthquake simulator on a world map. Click
anywhere (or pick a preset scenario) and watch P/S waves, city and
regional intensity, early-warning times, estimated building damage,
liquefaction and landslide hazard, and tsunami threat unfold. Works
offline.

> **Bu bir eğitim simülasyonudur.** Gerçek deprem bilgisi için AFAD,
> Kandilli, JMA veya USGS gibi resmi kurumları takip edin.
>
> **This is an educational simulation.** For real earthquake information,
> follow official agencies such as AFAD, Kandilli, JMA or USGS.

![2023 Kahramanmaraş Mw 7,8: Shindo kutuları, il vurgusu, heyelan karesi ve bildirimler](docs/images/kahramanmaras.png)

![2011 Tōhoku Mw 9,1: JMA kategorileriyle tsunami kıyı şeridi ve varış bildirimleri](docs/images/tohoku-tsunami.png)

## Özellikler / Features

- **Sonlu fay modeli:** tek düzlem ya da haritada çizilen çok parçalı
  fay izi (en çok 31 parça; NGA-West2 GC2 mesafeleri); sığ kabuk,
  dalma-batma arayüzü ve levha içi depremler. Slab2 ile levha geometrisi
  önerisi. Kahramanmaraş, İzmit ve Ridgecrest senaryoları USGS'in çok
  parçalı kırılma izini kullanır. / Finite-fault source: a single plane or
  a multi-segment fault trace drawn on the map (GC2 distances); crustal,
  interface and intraslab earthquakes.
- **Yer hareketi:** sığ kabukta dört NGA-West2 modelinin (ASK14, BSSA14,
  CB14, CY14) eşit ağırlıklı ortalaması, dalma-batmada Parker vd. (2020;
  bölgesel katsayılarla), ak135 seyahat süreleri, USGS Vs30 zemin haritası.
  Sağ panelden model ağırlıkları değiştirilebilir, Akkar, Sandıkkaya ve
  Bommer (2014) Avrupa–Orta Doğu modeli eklenebilir. / Ground-motion model
  weights are adjustable; Akkar et al. (2014) can be added.
- **Şiddet:** JMA Shindo (0–7) ya da MMI (Worden vd. 2012), şehir
  kutuları, il / eyalet vurgusu, ±1σ belirsizlik aralığı.
- **Varsayımsal erken uyarı** (JMA ölçütü) ve bildirim akışı.
- **Kendi verin:** fay izi (GeoJSON), Vs30 zemin haritası (GeoTIFF) ve
  bina envanteri (CSV) yüklenebilir (Veri menüsü; dosya yolu ya da
  sürükle-bırak). / Load your own fault trace, Vs30 map and building
  inventory (Data menu).
- **Tepki spektrumu:** haritada sağ tıklanan noktada %5 sönümlü spektrum
  (0,02–6 s, medyan ve ±1σ), kullanıcının girdiği S_S / S_1 ile TBDY-2018
  yatay elastik tasarım spektrumuyla üst üste; CSV kaydı (Veri menüsü). /
  Response spectrum at a right-clicked site with the TBDY-2018 design
  spectrum overlay.
- **Yapay ivme kaydı:** tepki spektrumu penceresinde, senaryo tahminine ya
  da TBDY spektrumuna uyumlu rastgele fazlı kayıt (ETABS / SAP2000 için
  zaman–ivme .txt). Eğitim ve ön inceleme içindir; TBDY-2018 2.5.1 gereği
  tasarımda gerçek kayıtlar önceliklidir. / Spectrum-compatible synthetic
  accelerogram (education only, not for design).
- **Gerçek depremler (isteğe bağlı, internet):** USGS ve EMSC'den son 30
  günün, Kandilli Rasathanesi'nden (KOERI) son 500 depremi; seçileni senaryo olarak yükleme (USGS'te ShakeMap
  kırılma modelinden çok parçalı iz ya da fay düzlemi, kırılmaya uyan
  moment tensörü düzlemi; Slab2 ile ortam tahmini) ve ShakeMap istasyon
  kayıtlarıyla karşılaştırma. Yalnızca istenince bağlanır. / Recent
  earthquakes from USGS, EMSC and Kandilli (KOERI), loadable as scenarios and comparable
  with ShakeMap station records.
- **Otomatik rapor:** dışa aktarmada Markdown ve tarayıcıda yazdırılabilir
  HTML (PDF için "Yazdır"): deprem, en çok etkilenen şehirler ve iller,
  hasar, zemin yenilmesi, tsunami, erken uyarı, sınırlar, kaynaklar. /
  Automatic Markdown / printable HTML report.
- **Dışa aktarma:** sarsıntı haritaları GeoTIFF (JMA şiddeti, PGV, PGA),
  şehir / bölge tabloları CSV, fay izi ve zemin yenilmesi GeoJSON
  (EPSG:4326; QGIS / ArcGIS). / Export shaking GeoTIFFs, city and region
  CSVs and GeoJSON layers.
- **Bina hasarı:** Türkiye ve Avrupa için ESRM20 (hasar durumları);
  Japonya, ABD, Meksika ve dünya için GEM bina stoku ve zafiyet modelleri
  (ortalama hasar oranı; veri paketinde ayrı klasör, CC BY-NC-SA).
- **Kritik tesisler:** hastane, köprü, viyadük, baraj, trafo merkezi ve
  doğalgaz hatlarında tahmini sarsıntı; türe göre özet, sıralı liste, CSV,
  haritada işaretler (dünya geneli, OpenStreetMap). / Estimated shaking at
  critical facilities worldwide.
- **Yollar ve hastaneye erişim:** köprü ve tünel hasarı, sıvılaşma,
  heyelan ve fay atımıyla kapanması olası yollar; şehirlerden en yakın
  hastaneye süre (önce / sonra) ve hastaneden kopan yol ağı (dünya yol
  ağı, OpenStreetMap; yöntem Hazus). / Road closures and hospital
  access times (world road network).
- **Tehlike haritası (ESHM20):** Avrupa ve Türkiye için 50 yılda %10 ve %2
  aşılma olasılıklı PGA ve spektral ivme; tepki spektrumunda eş tehlike
  spektrumu. / ESHM20 hazard maps and uniform hazard spectra.
- **Toplu senaryo:** bir fay üzerinde büyüklük aralığında çok sayıda
  deprem, ortalama ve en kötü şiddet haritası. / Batch scenarios on one
  fault with mean and worst-case maps.
- **Zemin yenilmesi:** sıvılaşma (Zhu vd. 2017) ve heyelan (Nowicki
  Jessee vd. 2018), USGS sarı uyarı eşiğiyle ~25 km'lik kareler.
- **Tsunami:** Okada (1985) taban deformasyonu, fast marching varış
  süreleri, yakın alan tırmanması (Riquelme vd. 2015), JMA kategorileriyle
  kıyı şeridi.
- **12 hazır senaryo** (doğrulama depremleri): 2023 Kahramanmaraş, 1999
  İzmit, 1999 Düzce, 2020 Elazığ, 2020 Sisam, 2016 Kumamoto, 1995 Kobe,
  2019 Ridgecrest, 2011 Tōhoku, 2024 Noto, 2010 Maule, 2017 Puebla.
- **Harita altlığı (Türkiye):** ana yollar numara levhalarıyla (D010,
  O-4, E 80), demiryolları ve ilçe sınırları (yakınlaşınca;
  OpenStreetMap). / Türkiye main roads with route shields, railways and
  district boundaries.
- Ekran görüntüsü (F12, ~/Seismira), klavye kısayolları (F1) ve ilk
  açılışta kısa tanıtım turu. / Keyboard
  shortcuts (F1) and a short first-run tour.
- Türkçe ve İngilizce arayüz, koyu ve açık tema, çok yazı sistemli metin
  (Noto yazı tipleri), "hareketi azalt" ayarı, WCAG AA kontrastı, kalite
  ayarı.

Her formül yayımlanmış kaynağından alınır ve birim testiyle denetlenir;
sonuçlar gerçek depremlerle karşılaştırılır (`docs/dogrulama.md`).
Every formula comes from its published source with unit tests; results
are validated against real earthquakes (`docs/dogrulama.md`).

Durum: son sürüm **v0.1.5** (2026-11-29; ilk sürüm v0.1.0, 2026-11-23). Geliştirme sürüyor.
Status: latest release **v0.1.5** (2026-11-29; first release v0.1.0,
2026-11-23). Development continues.

## Eklenecekler / Roadmap

Planlanan özellikler, önceliğe göre. Sıra ve zamanlama kesin değildir.
Planned features by priority; order and timing are not fixed.

### Önemli öncelik / High

Sismoloji ve yapı / Seismology and structures:

- **Eurocode 8 tasarım spektrumu:** tepki spektrumu penceresinde TBDY-2018'in
  yanında EC8. / Eurocode 8 design spectrum next to TBDY-2018.

Veri ve analiz / Data and analysis:

- **AFAD deprem listesi:** gerçek depremler penceresine AFAD kaynağı
  (kullanım izni istendi). / AFAD earthquake list (permission requested).
- **Küresel olasılıksal tehlike:** Avrupa ve Türkiye dışı için GEM küresel
  tehlike haritası (ticari olmayan lisans; ESHM20 haritaları ve fay
  üzerinde toplu senaryo yapıldı). / Global hazard outside Europe (GEM,
  non-commercial; ESHM20 maps and batch scenarios are done).

### Normal öncelik / Normal

- Görsel iyileştirmeler: harita stili, panel düzeni, yumuşak geçişler. /
  Visual polish.
- Yeni arayüz dilleri (Japonca, İspanyolca…). / More UI languages.
- Simülasyonu video / GIF olarak kaydetme (ekran görüntüsü yapıldı). /
  Video / GIF capture (screenshots are done).
- Yüksek çözünürlüklü kıyı ve ayrıntı paketleri, GPU tsunami
  simülasyonu. / High-resolution coast packs, GPU tsunami simulation.

## İndirme / Download

Hazır paketler (Windows, macOS Apple Silicon / Intel, Linux):
[Sürümler / Releases](https://github.com/Kamtasyaa/seismira/releases/latest)
(v0.1.6'dan itibaren her biri ~0,75 GB; v0.1.5 ~1,85 GB). Arşivi açıp
`seismira` dosyasını çalıştırmanız yeterli; ayrıntılar arşivdeki
`KURULUM.txt` dosyasında. Yol ağı (~1,09 GB) GitHub'ın dosya başına 2 GiB
sınırı yüzünden ayrı dosyadır; uygulamada Veri → Yollar ve hastaneye erişim
penceresinden tek tıkla indirilir.

Uygulama **imzasızdır** (kod imzalama ücretli): Windows'ta "Ek bilgi →
Yine de çalıştır", macOS'ta Sistem Ayarları → Gizlilik ve Güvenlik →
"Yine de Aç".

Not: Windows sürümü yalnızca CI'da derlenip test ediliyor; gerçek bir
Windows bilgisayarda denenmedi. Sorun görürseniz log dosyasıyla
(`KURULUM.txt`) bildirin.

Prebuilt packages for Windows, macOS and Linux are on the
[Releases](https://github.com/Kamtasyaa/seismira/releases/latest) page
(~0.75 GB each from v0.1.6; the ~1.09 GB road network is a separate
file, downloaded in the app from Data → Roads and hospital access). The app is **unsigned**: on Windows choose "More info → Run
anyway"; on macOS use System Settings → Privacy & Security → "Open
Anyway". See `KURULUM.txt` in the archive.

Note: the Windows build is compiled and tested only in CI; it has not been
tried on a real Windows PC. Please report problems with the log file
(see `KURULUM.txt`).

## Kaynaktan derleme / Build from source

```bash
python3 scripts/prepare_data.py   # veri (bir kez) / data (once)
cargo run --release -p seismira-app
```

Zemin yenilmesi katmanları için (büyük indirme, ~3,6 GB) / for the ground
failure layers (large download): `python3 scripts/prepare_data.py --ground`.
GEM paketi (CC BY-NC-SA, ticari kullanım yok) / GEM package:
`python3 scripts/prepare_data.py --gem`. Kritik tesisler ve yol ağı
(OpenStreetMap, ~90 GB indirme) / critical facilities and road network:
`--infra`, `--roads`. Dağıtım veri paketi / release
data bundle: `python3 scripts/package_data.py <sürüm>`.

## Veri talepleri / Data requests

Bazı veri setleri açıkça yeniden dağıtılabilir değil. Kurumlardan izin ya
da veri istendi; yanıt gelene kadar bu veriler yalnızca yerelde
kullanılır, uygulamayla dağıtılmaz.

Some datasets are not openly redistributable. Permission or data was
requested from the institutions below; until they reply, such data is
used locally only and is not shipped with the app.

| Kurum / Institution | Ne için / Purpose | Durum / Status |
|---|---|---|
| PEER, UC Berkeley (NGA-West2) | Ölçülmüş kayıtlarla CY14 doğrulaması / CY14 validation with recorded ground motions | Kayıt izni verildi; yeniden dağıtım sorusu yanıtsız / Registration approved; redistribution question unanswered |
| Universidade de Santiago de Compostela (Fan vd. yeraltı su seviyesi) | Sıvılaşma (Zhu 2017 genel model) / Liquefaction (general model) | İzin bekleniyor; dağıtılan sürümde kıyı modeli / Pending; shipped build uses the coastal model |
| Universität Hamburg (GLiM vektör litoloji) | Heyelan / Landslides | İzin istendi (2026-11); dağıtılan sürümde açık lisanslı 0,5° GLiM (CC BY 3.0) / Requested; shipped build uses the open 0.5° GLiM |
| Boğaziçi Üniv. Kandilli Rasathanesi (KOERI) | Deprem kataloğu ve dalga biçimi kayıtları (doğrulama) / Catalogue and waveforms (validation) | Yanıt geldi (2026-11-30): veriler herkese açık, üniversiteye atıfla kullanılabilir. Vs30 ve bina verisi yok / Replied: open to all with attribution; no Vs30 or building data |
| Düzce Üniv., İTÜ, ODTÜ EERC, DEÜ | Türkiye verileri (kayıtlar, zemin) / Turkish data (records, site) | İstendi; yanıt bekleniyor / Requested; pending |
| NIED J-SHIS (Japonya) | Zemin verisinin (Vs30) kullanım teyidi / Confirmation of site data use | Kullanım koşulları izin veriyor; teyit istendi / Terms allow use; confirmation requested |

Japonya'daki diğer veriler (JMA, e-Stat) Devlet Standart Kullanım
Koşulları (CC BY 4.0 uyumlu) ile yayımlanıyor; izin gerekmez.
Other Japanese data (JMA, e-Stat) is published under the Government
Standard Terms of Use (CC BY 4.0 compatible); no permission needed.

Ayrıntılar ve lisanslar / Details and licences: `docs/veri.md`,
`data/SOURCES.toml`, uygulamada / in the app: Yardım → Veri kaynakları ve
lisanslar / Help → Data sources and licenses.

## Lisans / License

Kod: GPL-3.0-or-later (bkz. `LICENSE`). Veriler kendi lisanslarıyla
dağıtılır; ayrıntı `data/SOURCES.toml` ve `docs/veri.md`. GEM paketiyle
dağıtılan sürüm satılamaz (CC BY-NC-SA).

Code: GPL-3.0-or-later (see `LICENSE`). Data is distributed under its own
licences; see `data/SOURCES.toml` and `docs/veri.md`. Builds bundled with
the GEM package may not be sold (CC BY-NC-SA).
