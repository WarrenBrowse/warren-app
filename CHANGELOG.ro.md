# Jurnal de modificări

Traducerea în română a notelor de versiune afișate în aplicație atunci când
este propusă o actualizare. `ci/build-version-metadata.py` extrage secțiunea
versiunii publicate și o adaugă în manifestul semnat, alături de varianta în
engleză.

O versiune care lipsește din acest fișier se afișează în engleză, iar acesta
este comportamentul dorit: mai bine note într-o altă limbă decât nicio notă.
Titlurile `## [X.Y.Z]` trebuie să rămână identice cu cele din `CHANGELOG.md`,
extragerea se face după numărul de versiune. Prefixul de platformă (`[macOS]`,
`[Windows]`, `[linux]`) este citit de aplicație, păstrați-l ca atare.

## [1.1.83] - 2026-12-22
### Reparat
- [Windows, macOS, Linux] Conectarea durează cam o secundă când serviciul Warren abia a pornit.
  Prima conectare putea dura peste cincisprezece secunde sau rămânea blocată până la încercarea
  următoare.
- [Linux] Un tunel care funcționează nu mai este reconectat la vreo cincisprezece secunde după ce
  s-a stabilit. Serviciul credea că sistemul este offline cât timp se configurau rutele tunelului.
- [Windows, macOS, Linux, Android] Datele de acces ale unui cont nu mai sunt reînnoite după ce alt
  cont s-a conectat.

## [1.1.81] - 2026-12-21
### Securitate
- [macOS] Fraza de recuperare este păstrată în keychain-ul sistemului, criptată și dată doar
  serviciului Warren, în locul unui fișier în clar pe care orice copie sau backup al discului îl
  lua ca atare. Actualizarea mută singură fraza acolo și șterge fișierul, iar contul rămâne
  conectat.

## [1.1.79] - 2026-12-21
### Modificat
- [Windows] Dezinstalatorul spune, acolo unde propune ștergerea setărilor, că ele conțin copia
  frazei de recuperare a contului păstrată pe acest computer și că, după ștergerea lor, doar fraza
  notată restaurează contul.

### Reparat
- [Windows, macOS, Linux] `warren account get` spune că abonamentul a expirat odată ce timpul
  contului s-a terminat, și cum se adaugă timp. Afișa „active” lângă o dată de expirare deja
  trecută.
- [macOS] Contul rămâne când aplicația e mutată în Coș, astfel încât o reinstalare găsește același
  cont. Dezinstalarea care urma ștergea fraza de recuperare salvată pe Mac, și odată cu ea contul,
  dacă fraza nu fusese notată.
- [Windows, macOS, Linux] Nu mai anunța „Contul a expirat” pentru un cont abia creat, care nu a avut
  încă timp. Notificarea apărea în mijlocul asistentului de configurare.
- [Windows, macOS, Linux] „Conectați-vă” și „Reconectați-vă” devin inactive în meniul din bara de
  sistem odată ce contul nu mai are timp. Un clic lăsa internetul blocat de kill switch în loc să
  conecteze.
- [Android] Asistentul de configurare se reia la pasul abonamentului când aplicația a fost închisă
  acolo și redeschisă. Mergea direct la ecranul principal, iar asistentul nu mai era oferit.

## [1.1.78] - 2026-12-20
### Modificat
- [Windows, macOS, Linux, Android] Nicio schimbare față de 1.1.77. Această versiune aduce în App
  Store corecția iOS de mai jos.

### Reparat
- [iOS] Tunelul conectat se oprește imediat ce contul rămâne fără timp sau o rambursare îi încheie
  timpul, iar aplicația arată că contul nu mai are timp. Tunelul rămânea activ cât timp îi țineau
  jetoanele de sesiune, până la două zile.

## [1.1.77] - 2026-12-20
### Adăugat
- [Windows, macOS, Linux, Android, iOS] Elveția și Suedia au propriul peisaj pe ecranul de
  conectare odată conectat, în locul câmpiei cu camerele.

### Reparat
- [Windows, macOS, Linux] Un cont nou rămâne în asistentul de pornire cât timp cumpără primul
  abonament. După cumpărare, aplicația redeschidea asistentul de la primul pas și arăta a doua oară
  fraza de recuperare, ca și cum s-ar fi creat un alt cont.
- [iOS] După crearea unui cont, asistentul de pornire trece de la pasul de bun venit direct la
  pasul de abonament. Asistentul arăta din nou fraza de recuperare imediat după salvarea ei, ca și
  cum s-ar fi creat un alt cont.
- [Windows, macOS, Linux, Android] Tunelul conectat se oprește imediat ce contul rămâne fără timp
  sau o rambursare îi încheie timpul, iar aplicația arată că contul nu mai are timp. Tunelul
  rămânea activ până la următoarea reconectare.

## [1.1.76] - 2026-12-19
### Modificat
- [Windows, macOS, Linux, Android] Nicio schimbare față de 1.1.75. Această versiune aduce în App
  Store corecția iOS de mai jos.

### Reparat
- [iOS] Fereastra de valorificare a voucherului, deschisă din ecranul Timp expirat, se închide după
  ce voucherul e valorificat. Rămânea deschisă pe formular, fără confirmare și cu un buton Anulare
  care nu făcea nimic, până la repornirea aplicației.

## [1.1.75] - 2026-12-19
### Adăugat
- [Android] Contul se poate șterge din aplicație: întâi pe server, apoi de pe dispozitiv.
- [iOS] O temă luminoasă pentru ecranul de conectare și o setare Temă: Sistem, Întunecată sau
  Luminoasă. Sistem urmează aspectul dispozitivului și rămâne întunecată când dispozitivul nu indică
  niciunul.
- [iOS] Vezi avertismentele înregistrate pe contul tău când un port redirecționat e închis după o
  raportare de abuz: o notificare pentru fiecare avertisment, un banner cu referința dosarului care
  deschide pagina despre contestare, și lista completă în ecranul port forwarding cu adresa la care
  să scrii. Avertismentele apar imediat ce actualizarea de server corespunzătoare e activă.
- [iOS] Vezi revocarea contului, cu ziua în care se încheie când există una, în loc de o simplă
  deconectare, iar conexiunea se oprește când revocarea e aflată în timpul unei sesiuni.
- [iOS] Află când serverul refuză un port redirecționat din lipsă de drept de port, iar aplicația
  cere din nou automat în loc să se oprească la primul refuz.

### Modificat
- [iOS] Ștergerea unui cont se confirmă cu ultimele patru caractere ale adresei portofelului, iar
  rândul contului se numește adresa portofelului, ca în aplicația desktop.
- [Android, iOS] Versiunile din Google Play și App Store nu oferă nicio achiziție: aplică vouchere,
  restaurează un portofel care are deja timp, arată timpul rămas și se actualizează doar din
  magazinul lor.
- [Android, iOS] Versiunile din magazine deschid paginile site-ului fără meniul, butonul de
  instalare și subsolul acestuia.

### Reparat
- [Windows, macOS, Linux, Android, iOS] Reconectarea folosește cheile de criptare pe care serverul
  le certifică în acel moment, așa că o reconectare după reînnoirea cheilor lui nu mai eșuează.
- [iOS] O schimbare a setării Forțează toate aplicațiile, făcută după pornirea VPN-ului, se aplică
  atunci când e găsită o actualizare.
- [iOS] Prezintă un drept de port cu fiecare cerere de port redirecționat, ca pe celelalte
  platforme, astfel încât serverele care îl cer acordă portul în loc să-l refuze.
- [iOS] Semnează conexiunea cu portofelul afișat în aplicație. Folosea o cheie derivată din aceeași
  frază de recuperare, dar diferită de adresa afișată, așa că serverele nu vedeau abonamentul pe ea.
- [iOS] Vezi revocarea când un voucher sau o achiziție App Store e refuzată pentru un cont revocat.
  Nicio achiziție nu pornește, iar o achiziție deja plătită rămâne în așteptare, ca să fie creditată
  după încheierea revocării.
- [iOS] Aplicația spune că acest cont folosește deja numărul maxim de dispozitive simultane când
  celelalte dispozitive ale lui ocupă toate conexiunile la care are dreptul, în loc de o simplă
  deconectare.
- [iOS] Deconectează VPN-ul și elimină configurația lui la ieșirea din cont sau la ștergerea
  portofelului, ca tunelul să nu poată nici rămâne deschis, nici reporni la cerere pentru un
  portofel care a părăsit dispozitivul.
- [iOS] Port forwarding-ul, tokenurile de sesiune și ecranul contului funcționează și pe un
  dispozitiv al cărui ceas are o abatere de peste un minut: fiecare cerere semnată ia acum ceasul
  serverelor de la primul refuz întâlnit.
- [iOS] Aplicația spune că ceasul acestui dispozitiv nu e corect, cu câte secunde și în ce sens,
  când serverele refuză port forwarding-ul din acest motiv, în loc să spună că drepturile de port
  s-au epuizat.
- [iOS] Aplicația alege un server de intrare pe care rețeaua folosită îl poate atinge, adică pe o
  rețea doar IPv6 un server care răspunde pe IPv6.
- [iOS] Păstrarea aceleiași identități de sesiune de la o pornire a VPN-ului la următoarea, astfel
  încât tunelul își regăsește adresa și portul ales după o repornire.
- [iOS] Aplicația arată protecția post-cuantică pe care conexiunea o folosește efectiv, în locul
  setării.
- [iOS] VPN-ul pornește când sistemul îl pornește la cerere, lista de servere e cerută din nou la
  pornire cu revenire la ultima copie verificată, iar sesiunea se încheie când VPN-ul se oprește.
- [iOS] Aplicația semnalează o eroare în loc să se închidă când motorul tunelului sau portofelul
  eșuează, iar fraza de recuperare poate fi afișată cu Face ID.

### Securitate
- [iOS] Tastaturile terțe sunt refuzate, iar fraza de recuperare e ascunsă cât timp ecranul e
  înregistrat sau oglindit.
- [iOS] App Transport Security rămâne activ, iar cu extensia VPN se partajează doar sămânța
  portofelului.
- [iOS] Schimbul de chei post-cuantic rămâne obligatoriu când setările nu pot fi citite.
- [Windows, macOS, Linux] Cererile către forum pleacă cu un user agent generic și fără limbă, în
  locul versiunilor aplicației, Chrome, Electron și ale sistemului.
- [iOS] Verificarea versiunii, directorul multi-hop și localizarea pleacă cu un user agent generic,
  fără versiunea aplicației, a build-ului sau a sistemului, fără limba dispozitivului, cookie-uri
  sau validatori de cache.
- [Windows, macOS, Linux] O actualizare de producție e acceptată doar dacă poartă semnătura cheii de
  actualizare de producție, pe care niciun alt canal nu o deține.

## [1.1.73] - 2026-12-14
### Reparat
- [Windows, macOS, Linux] Pictograma din bara de sistem și din bara de meniu are margini netede.
  Versiunea 1.1.72 o desena doar din pixeli întregi, ceea ce transforma fiecare diagonală și curbă
  a lui W într-o scară. Fiecare dimensiune e acum desenată cu marginile netezite pentru dimensiunea
  ei, cum își desenează sistemul propriile pictograme, iar bara primește în continuare dimensiunea
  pe care o afișează.

## [1.1.72] - 2026-12-14
### Reparat
- [Windows, macOS, Linux] Pictograma din bara de sistem și din bara de meniu e clară la orice
  scalare a ecranului. Fiecare dimensiune de la 16 la 80 px e desenată pixel cu pixel, fără pixeli
  acoperiți pe jumătate pe margini, iar aplicația îi dă barei dimensiunea pe care o afișează: pe
  Windows la orice scalare de la 100 la 500 %, inclusiv cele personalizate; pe Linux la dimensiunea
  pictogramelor din panourile GNOME și Plasma. După o schimbare de scalare făcută fără deconectare,
  Windows poate lăsa zona de notificare deplasată cu o jumătate de pixel, ceea ce estompează toate
  pictogramele din ea: aplicația își scoate atunci pictograma din bară pentru o secundă, după ce
  schimbarea s-a încheiat, iar Windows o așază din nou pe pixeli întregi.

## [1.1.71] - 2026-12-13
### Modificat
- [Windows, macOS, Linux, Android] Cere tokenurile de sesiune sub cheia clasei de lățime de bandă a
  contului, și atâtea tokenuri câte permite limita de dispozitive a contului: un exit aplică debitul
  contului fără să afle ce cont servește.

## [1.1.70] - 2026-12-11
### Modificat
- [Windows, macOS, Linux] Redesenează W-ul Warren din bara de sistem și din bara de meniu cu un
  contur de grosime constantă, care rămâne clar la dimensiuni mici, o culoare pentru fiecare stare a
  conexiunii, ambele urechi vizibile și după ce W-ul se umple, și un punct de notificare mai mare,
  despărțit de W.

### Reparat
- [Android, iOS] Așază textul în birmană, thailandeză, arabă și persană pe rânduri atât de înalte
  cât cere scrierea lor: semnele suprapuse deasupra și dedesubtul literelor atingeau rândul
  următor.

## [1.1.69] - 2026-12-10
### Reparat
- [Windows, macOS, Linux] Conectează din nou la o ieșire personalizată. O ieșire găzduită de
  utilizator nu acceptă niciun jeton de acces Warren și refuza orice sesiune de când sesiunile
  poartă unul: unei astfel de ieșiri nu i se mai arată niciun jeton, nicio ancoră de rută și niciun
  drept de port, iar sesiunea este semnată cu o cheie doar a tunelului ei.
- [Windows, macOS, Linux] Numește o ieșire personalizată, pe durata conexiunii la ea, cu numele dat
  în formularul ei, pe ecranul principal și în linia de comandă, în loc de țara aleasă în lista de
  servere.
- [Windows, macOS, Linux] Cere accesul beta când linia de comandă creează un cont pe o versiune beta
  și adaugă `account beta-access` pentru a-l cere din nou. Trimitea la cumpărarea de credit, pe care
  beta nu îl vinde.
- [Windows, macOS, Linux, Android, iOS] Se adresează utilizatorului într-un singur registru pe limbă
  în cele trei aplicații: „je” în neerlandeză, „tú” în spaniolă, „dumneavoastră” în română, „您” în
  chineză și „Sie” în germană.
- [Linux] Se reconectează în câteva secunde după un `systemctl restart` al serviciului în timpul
  conexiunii. Serviciul repornit păstra blocarea de la pornirea sistemului, care nu lasă nimic să
  ajungă la serverele Warren, până la prima sa încercare de conectare, așa că prima sa cerere de
  jetoane de acces eșua și tunelul aștepta circa 20 de secunde următoarea cerere.
- [Android] Ia blocarea fișierului la salvarea evidenței documentelor semnate ale serverelor pe care
  aplicația le-a verificat, ca pe celelalte platforme. Android o salva fără blocare și înregistra un
  avertisment în jurnal la fiecare salvare.

## [1.1.68] - 2026-12-10
### Adăugat
- O frază de recuperare scrisă în oricare dintre cele zece liste de cuvinte BIP-39 (chineză, cehă,
  franceză, italiană, japoneză, coreeană, portugheză sau spaniolă, pe lângă engleză) se deschide,
  așa cum o citesc celelalte aplicații Warren. Portofelul deschis e cel generat de textul ei. O
  frază nouă e generată în continuare în engleză.
- Lista serverelor Warren se citește într-o versiune semnată cu o cheie care asociază o semnătură
  clasică cu una post-cuantică, fiecare conexiune HTTPS către serverele Warren propune mai întâi un
  schimb de chei conceput să reziste calculatoarelor cuantice, iar informațiile de actualizare sunt
  acceptate semnate la fel, alături de semnătura lor clasică.

### Modificat
- Fraza de recuperare a unui portofel nou are 24 de cuvinte în loc de 12. Un portofel creat
  anterior își păstrează fraza de 12 cuvinte, iar ambele lungimi își deschid în continuare
  portofelul.
- [macOS] În split tunneling în modul doar incluse, conexiunile pe care macOS le face singur către
  servere de pe internet trec prin tunel: partajări SMB, NFS și AFP, și poate Partajarea
  internetului. Un server care acceptă doar adresa ta proprie le va refuza.
- [Windows, macOS, Linux] Descrierea Partajării rețelei locale spune că dispozitivele din rețeaua
  locală se accesează după adresa IP: numele date de router nu funcționează cât timp ești conectat,
  deoarece interogările DNS rămân în tunel.

### Reparat
- [Windows, macOS, Linux] `warren status -v` și detaliile conexiunii arată TCP pentru server când
  rețeaua blochează UDP și tunelul trece prin TCP. Ambele arătau UDP.
- [Android, iOS] Detaliile conexiunii arată TCP pentru server când rețeaua blochează UDP și tunelul
  trece prin TCP. Arătau UDP.
- [Windows, macOS, Linux] Aplicația contactează serverul Warren când pornește din spatele propriului
  kill switch fără nicio adresă de server salvată, de exemplu după o actualizare pe un calculator
  care pierduse această adresă: aplicația are acum adresa la ea și o folosește în acest caz, în loc
  să lase calculatorul fără internet până la un clic pe Deconectare.
- [Windows, macOS, Linux] Un cont care nu a configurat Warren pe calculator află că doar contul care
  l-a configurat îl poate folosi și că deconectarea din Warren în acel cont îl eliberează. Mesajul
  spunea că și un administrator îl poate folosi, iar aplicația refuză un cont de administrator ca
  pe oricare altul.
- [Android] Un raport de problemă spune dacă Warren rulează ca VPN permanent cu conexiunile fără
  VPN blocate, așa cum aplicația a înregistrat-o la ultima pornire a tunelului, și când. Pe
  Android 17, raportul spunea doar că nu poate citi setarea sistemului.

## [1.1.66] - 2026-12-06
### Modificat
- [Windows, macOS, Linux] Ecranele de autentificare și de frază de recuperare afișează întreagă o
  frază de recuperare de 24 de cuvinte (grila de cuvinte, câmpul și contorul de cuvinte), iar textul
  lor nu mai vorbește de 12 cuvinte. Un portofel nou primește în continuare 12 cuvinte.

### Reparat
- Adresa tunelului rămâne aceeași, fără niciun pachet pierdut, când o conexiune cu două salturi
  revine la intrarea fixată în primul minut al unei ore. Această revenire primea altă adresă de la
  server și reconstruia tunelul, ceea ce întrerupea conexiunile pentru o clipă.
- Tunelul își revine mai repede după o cale de rețea care pierde pe tăcute pachetele mari, cu noua
  versiune a bibliotecii QUIC pe care rulează.
- [Linux] Aplicația numește comanda pe care versiunea instalată o livrează cu adevărat când un port
  redirecționat e ținut de un program nepornit în tunel: `warren-include-beta` în beta, nu
  `warren-include`.
- [macOS] Fereastra rămâne deschisă când tastezi un spațiu într-un câmp de text. După ce fereastra
  era deschisă din pictograma din bara de meniu, tasta spațiu apăsa pictograma și ascundea
  fereastra.
- [Linux] Nu mai căuta din nou ce program ține un port redirecționat la o citire a stării care
  urmează alteia la mai puțin de o secundă și jumătate. O astfel de citire putea totuși reface
  căutarea, care parcurge toate programele care rulează.
- [Windows, macOS, Linux] Fiecare notificare apare o singură dată în spatele punctului de
  notificare. Anunțul de actualizare era adăugat din nou la fiecare deschidere a ferestrei.
- [Windows, macOS, Linux] Serviciul Warren are 20 de secunde în loc de 3 ca să trimită jurnalele
  sale într-un raport de problemă, iar raportul spune de ce lipsesc când nu le-a putut trimite.
- [Windows, macOS, Linux, Android] Alegerile automate și de rezervă, precum și alegerea unei țări
  sau a unui oraș, lasă deoparte un server care nu oferă protecția post-cuantică cerută de
  conexiune, în loc să-l încerce și să eșueze.

### Securitate
- [Android] Tunelul e protejat mereu prin schimbul de chei post-cuantic, fără revenire la cel
  clasic, astfel încât traficul înregistrat azi să nu poată fi decriptat mai târziu de un calculator
  cuantic. Toate serverele îl suportă.

## [1.1.65] - 2026-12-05
### Adăugat
- [Linux] Port forwarding spune acum când portul său e ocupat de o aplicație care nu îi poate
  răspunde.

### Reparat
- [Android] Aplicația părăsește un server pe care lista semnată de servere îl scoate din funcțiune
  sau îl marchează drept server care nu mai răspunde: recitește lista când o conexiune e refuzată
  sau pierdută și trece pe alt server. Când toate serverele țării alese sunt scoase din funcțiune,
  conexiunea trece prin altă țară cu un anunț de mentenanță și revine singură la țara aleasă
  imediat ce un server de acolo e din nou disponibil. O conexiune fără niciun server disponibil
  spune asta.
- [Linux, macOS] Rețeaua rămâne disponibilă când o actualizare se instalează în timp ce VPN-ul e
  conectat. Actualizarea ștergea adresa serverului Warren de care noua versiune are nevoie ca să se
  reconecteze din spatele propriului kill switch, iar calculatorul rămânea fără internet până la un
  clic pe Deconectare. O actualizare păstrează acum această adresă, o salvează mai întâi dacă
  lipsește, iar aplicația o salvează din nou imediat ce poate.
- [Windows, macOS, Linux] Aplicația spune că Warren nu își poate contacta serverul și că
  Deconectarea readuce internetul, când conexiunea nu are niciun token de sesiune și serverul rămâne
  de neatins 45 de secunde, în loc să încerce să se conecteze în tăcere. Conexiunea revine singură
  imediat ce serverul răspunde.
- [Windows, macOS, Linux] Când o conexiune multi-hop trece pe alt server de intrare, închiderea
  sesiunii precedente ajunge la ieșire, care încetează imediat să-i mai trimită trafic, iar
  `warren status` arată intrarea folosită de conexiune.
- [Windows, macOS, Linux, Android] Aplicația arată data de sfârșit a abonamentului înregistrată de
  server după folosirea unui voucher, în locul datei din răspunsul la folosire, care putea fi
  greșită.

### Securitate
- [Linux] Cu Celelalte aplicații trec: Fără VPN, un program lăsat în afara tunelului nu mai poate
  fi contactat printr-un port redirecționat (putea răspunde expeditorului de pe adresa dvs. reală),
  iar un program pornit în tunel răspunde acum la TCP și UDP redirecționat de pe portul
  redirecționat.


## [1.1.63] - 2026-12-05
### Adăugat
- [Windows, macOS, Linux] Ecranul principal, `warren status` și `warren doctor` spun când locația
  aleasă e în mentenanță și conexiunea trece prin altă țară.

### Reparat
- [Windows, macOS, Linux] Aplicația nu mai blochează toată rețeaua când toate serverele țării alese
  sunt scoase din funcțiune pentru mentenanță sau nu mai răspund. Conexiunea trece prin altă țară
  cât timp lista semnată a serverelor o cere, și revine singură la țara aleasă imediat ce unul
  dintre serverele ei e din nou disponibil.
- [Windows, macOS, Linux] Aplicația părăsește starea Conectat în aproximativ 40 de secunde după ce
  tunelul a murit, pe când putea rămâne Conectată aproape trei minute.
- [Windows, macOS, Linux] `warren relay set multihop` și `warren relay set entry location`
  modifică setarea multi-hop cu care se conectează aplicația, iar `warren status` și
  `warren relay get` afișează această setare.
- [Windows, macOS, Linux] Porturile redirecționate rămân neschimbate când o setare e salvată, în loc
  ca fiecare să fie cerut din nou serverului.
- [Linux] Serviciul rămâne pornit când fluxul de schimbări de rute al sistemului se încheie, pe
  când înainte se oprea.
- [Android] Aplicația rămâne deconectată când apeși Deconectare în timpul unei reconectări, în loc
  să se reconecteze.
- [Android] Un voucher nu mai e anunțat ca refuzat când răspunsul la validarea lui s-a pierdut pe
  drum și noua încercare îl găsește deja folosit, fiindcă încercarea pierdută poate să-l fi
  creditat.

### Securitate
- [Android] Traficul și interogările DNS ale celorlalte aplicații rămân în VPN cât timp conexiunea
  e refăcută după o schimbare de locație, butonul Reconectare sau o schimbare de setare. Timp de 0,6
  până la 3,4 secunde de fiecare dată, ele ieșeau din telefon în afara tunelului, cu excepția
  cazului în care opțiunea Android „Blocați conexiunile fără VPN” era activată. O reconectare și o trecere
  automată la alt server păstrează și aceeași interfață VPN, a cărei înlocuire lăsa traficul să
  iasă timp de câteva milisecunde.
- [Android] Aplicațiile pe care le treci prin VPN rămân blocate când contul e interzis, celelalte
  aplicații trec în afara VPN-ului și Modul blocare e oprit, ca în toate celelalte cazuri de
  blocare.
- [Android] Adresa serverelor Warren e căutată în rețeaua telefonului pentru cererile pe care
  aplicația le face în afara tunelului. Ele foloseau o adresă obținută prin tunel, pe care serverul
  de ieșire al unei conexiuni cu două hopuri o putea alege, aflând astfel adresa telefonului.
- [Linux] Un pachet care poartă adresa tunelului nu mai e trimis niciodată în afara tunelului. O
  aplicație exclusă din tunel care răspundea unei conexiuni pe un port redirecționat își trimitea
  astfel răspunsul, iar acest răspuns e acum aruncat.
- [macOS, Linux] Celelalte conturi nu mai au drept de scriere în dosarul setărilor, iar cache-ul
  rămâne în dosarul setărilor când un alt cont al computerului recreează mereu dosarul de cache
  obișnuit.
- [Windows] Dosarele serviciului sunt create direct cu permisiunile lor finale, în loc să stea o
  clipă sub permisiunile moștenite de la dosarul părinte.

## [1.1.61] - 2026-11-27
### Reparat
- [macOS] Fereastra se deschide din nou la clic pe pictograma din bara de meniu după actualizarea
  la 1.1.60 pe macOS 27. Un modul nativ al aplicației era construit într-o formă pe care macOS 27
  refuză să o încarce, iar fereastra nu era pregătită niciodată. Aplicația se deschide acum fără
  acest modul, iar publicarea refuză o astfel de versiune.

## [1.1.60] - 2026-11-27
### Adăugat
- [Windows, macOS, Linux] Raportați o problemă din colacul de salvare de pe ecranul principal:
  descrieți-o într-o propoziție și trimiteți. Aplicația vă creează contul de forum dacă e nevoie,
  publică subiectul cu jurnalele și îl deschide în browser, deja conectat. Unde și cât de des apare
  problema devin opționale, sub „Mai multe detalii". Rapoartele rămân listate pe acel ecran, fiecare
  cu „Trimiteți jurnale noi".

## [1.1.59] - 2026-11-18
### Adăugat
- [Windows, macOS, Linux] Un ecran Licențe în Setări, Informații despre aplicație: textul GPL livrat
  cu aplicația, licența motorului tunelului, mențiunea Mullvad VPN AB și linkuri către codul sursă
  al versiunii instalate. Fiecare pachet desktop conține acum textul GPL.
- [Android] Un ecran Licențe cu textul GPL, licența motorului tunelului, mențiunea Mullvad VPN
  AB și codul sursă al versiunii instalate.
- [Windows, macOS, Linux, Android] Aplicația cere trei cuvinte dintr-o frază de recuperare nouă
  înainte de a folosi contul nou, ca o frază nenotată să fie observată cât timp încă poate fi
  citită.
- [Windows, macOS, Linux, Android] Fiecare server apare cu numele lui pe ecranul principal și
  în lista de locații. Un server fără nume păstrează eticheta derivată din cheia lui.
- [Windows, macOS, Linux, Android] Aplicația blochează conexiunea și spune că ceasul acestui
  dispozitiv nu e corect când două servere îi refuză ora.
- [Android] Cipul de rezistență cuantică apare cât timp conexiunea e protejată de schimbul de chei
  post-cuantic.
- [Android] Aplicația recomandă activarea opțiunilor VPN permanent și „Blocați conexiunile fără VPN”
  când una dintre ele e oprită, ca traficul să rămână blocat în timpul unei actualizări Warren sau
  dacă aplicația se oprește.
- [Windows, macOS, Linux] Un link către politica de confidențialitate în secțiunea Asistență, ca pe
  Android și iOS.
- [Windows, macOS, Linux] `warren status` listează split tunneling-ul în modul doar incluse și
  ieșirile pe aplicații printre funcțiile active.
- [Windows, macOS, Linux] `warren lan` marchează o plajă de adrese publică printre rețelele locale
  partajate și avertizează că traficul către ea iese în afara tunelului.
### Modificat
- [Windows, macOS, Linux, Android] Ecranul principal e reproiectat în jurul unui peisaj
  încadrat sub o bară de instrumente plutitoare, cu starea conexiunii, comenzile, cipurile de
  funcții și subsolul contului, în tema întunecată și în cea luminoasă. Rândul locației arată
  steagul rotund al țării și deschide detaliile conexiunii pe loc, bannerele de actualizare și de
  anunț sunt mai compacte, iar limita de viteză a versiunii beta trece în subsol.
- [Windows, macOS, Linux, Android] Textul aplicației folosește fontul Instrument Sans.
- [Windows, macOS, Linux] Cât timp setarea Tunel rezistent la atacuri cuantice e activă, ceea
  ce e implicit, conexiunea trece doar prin servere care oferă schimbul de chei post-cuantic. Cu
  setarea oprită, schimbul e folosit în continuare oriunde un server îl oferă. Schimbarea setării
  reconectează.
- [Windows, macOS, Linux, Android] Aplicația beta deschide site-ul, paginile de ajutor și
  pagina de plată ale versiunii beta, în locul celor ale versiunii de producție.
- [Windows, macOS, Linux, Android] warrenBrowse SRL apare ca editor.
- Abonamentul este descris la prima pornire ca timp plătit în avans, cu o reînnoire lunară opțională
  care poate fi oprită fără costuri. Textul spunea că nu există facturare recurentă.
- În franceză, fraza de recuperare are un singur nume în toate aplicațiile, termenul kill switch
  rămâne în engleză, iar promisiunea că aplicația nu lasă nicio urmă dispare.
- [Windows, macOS, Linux] Aplicația verifică răspunsurile de pe forum în fiecare minut doar cât timp
  fereastra e pe ecran, la fiecare zece minute cât e ascunsă, și deloc fără cont de forum sau cu
  notificările forumului oprite.
- [Windows, macOS, Linux] `warren unblock` spune când dezactivează modul de blocare și dă comanda
  care îl reactivează.
- [Windows, macOS, Linux] WireGuard și Mullvad dispar din ajutorul CLI, iar comanda moștenită de
  releu personalizat, pe care tunelul Warren o ignoră, e ascunsă. Ea funcționează în continuare
  pentru scripturile existente.
- [Android] Aplicația explică ce blochează kill switch-ul și modul de blocare: când conexiunea cade
  iar și iar sau contul e refuzat, traficul revine la rețeaua obișnuită, cu excepția cazului în care
  modul de blocare e activ, iar doar setarea Android „Blocați conexiunile fără VPN” îl ține blocat
  după o deconectare manuală.
- [Android] Tile-ul din setările rapide arată blocarea și conectarea în curs, iar conectarea se face
  direct din el.
- [Linux] Pe NixOS, serviciul pornește înainte ca rețeaua să fie online, iar traficul e blocat
  implicit la începutul pornirii, ca la celelalte pachete Linux.
### Eliminat
- [Windows, macOS, Linux] Setările care nu schimbau nimic în tunelul Warren: MTU, înlocuirea IP-ului
  serverului cu importul ei și Animarea hărții în aplicație, precum și comanda `anti-censorship` și
  opțiunile de tunel MTU, spațiul utilizatorului și IP-uri permise din CLI. Formatul setărilor trece
  la `v19`.
- Metodele de acces la API „Warren bridges”, „Encrypted DNS proxy” și „Domain fronting”, care
  depindeau de servere pe care Warren nu le operează. Accesul direct și proxy-urile SOCKS5 și
  Shadowsocks personalizate rămân disponibile.
### Reparat
- Rezolvatoarele DNS de blocare a conținutului sunt contactate la noile lor adrese din tunel
  (10.66.255.x). Cu Tailscale activ, vechile adrese cădeau în plaja Tailscale, iar interogările
  puteau ieși prin Tailscale în loc de tunel.
- [Windows, macOS, Linux] Rândul Împotriva cenzurii arată Pornit sau Oprit pentru obfuscarea Warren,
  așa cum o raportează serviciul. Rândul afișa o setare moștenită pe care tunelul Warren nu o citea.
- [Windows, macOS, Linux] Aplicația nu mai cere repornirea serviciului după activarea sau
  dezactivarea multi-hop, care se aplică imediat, iar indicatorul multi-hop deschide setările
  multi-hop.
- [Windows, macOS, Linux] Când fereastra se blochează, aplicația deschide o singură dată o fereastră
  nouă, în loc să se închidă împreună cu pictograma din bara de sistem.
- [Windows, macOS, Linux] Un cont refuzat sau o autentificare eșuată nu mai sunt confundate cu o
  frază de recuperare invalidă, iar un cont pe care serviciul îl refuză rămâne pe ecranul de lansare
  în loc de ecranul de bun venit.
- [Windows, macOS, Linux] Datele contului sunt cerute în continuare după un refuz al serverelor,
  astfel încât contul reapare imediat ce acestea răspund.
- [Windows, macOS, Linux] Mesajele despre o suspendare, o retragere sau un refuz al forumului trimit
  la pagina publică de ajutor.
- [Windows, macOS, Linux] Raportul de problemă colectat pentru un link de atașare la forum e șters
  când un link mai nou îl înlocuiește sau când expiră fără răspuns.
- [Windows, macOS, Linux] VPN-ul nu mai e raportat ca fiind conectat cât timp rutele lui nu sunt
  instalate.
- [Windows, macOS, Linux] Serviciul se oprește într-un timp limitat chiar dacă tunelul nu termină
  deconectarea, în loc să aștepte ca sistemul să-l oprească forțat.
- [Windows, macOS, Linux] `warren unblock --deep` funcționează din comanda din PATH, care nu își
  găsea utilitarul.
- [Linux] Pornește lansatoarele de rutare pe aplicații ale ediției instalate, astfel încât
  deschiderea unei aplicații în afara VPN-ului sau în VPN funcționează și în beta, iar un lansator
  care nu pornește este semnalat în loc să anunțe o lansare.
- [Linux] Pachetul .deb declară libdbus ca dependență, iar `warren-problem-report` indică binarul
  livrat de pachete.
- [Linux] Portofelul se păstrează la dezinstalarea pachetului .rpm, profilul AppArmor se păstrează
  la o actualizare, iar pachetele sysvinit și headless opresc o actualizare al cărei serviciu nu
  poate fi securizat, ca pachetul systemd.
- [Linux] Pachetele systemd sunt refuzate înainte de dezarhivare pe un sistem care nu folosește
  systemd, cu numele pachetului potrivit.
- [Linux] Versiunea beta și cea de producție au grupuri de split tunneling separate, ca să nu se
  încurce când sunt instalate amândouă.
- [macOS] Split tunneling-ul urmărește în continuare aplicațiile pe macOS 27.3.
- [macOS] DNS-ul funcționează și la o rafală de cereri: serviciul poate deschide mai multe fișiere,
  iar fiecare cerere redirecționată are o limită de timp.
- [macOS] Doar un program sau un pachet .app poate fi adăugat la rutarea pe aplicații.
- [macOS] O actualizare se oprește dacă serviciul anterior rămâne încărcat, iar programul de
  instalare al acestei ediții e recunoscut când aplicația e înlocuită.
- [Windows] Aplicația așteaptă serviciul când acesta e ocupat la pornire, în loc să eșueze
  verificarea că vorbește cu serviciul real.
- [Windows] Programul de instalare acționează doar asupra fișierelor de actualizare, programului și
  regulilor de firewall ale propriei ediții, astfel încât instalarea versiunii beta nu atinge
  versiunea de producție, și invers.
- [Windows] Erori de memorie reparate în schimbul dintre serviciu și driverul de split tunneling.
- [Android] Aplicația nu se mai închide când Android pornește VPN-ul fără aplicație, de exemplu prin
  VPN permanent.
- [Android] VPN-ul revine când Android repornește serviciul după oprirea procesului aplicației.
- [Android] Ecranul Limbă se deschide pe Android 12 și versiunile mai vechi, unde închidea
  aplicația.
- [Android] Un raport de problemă poate fi atașat pe forum pe Android 9 și versiunile mai vechi,
  unde colectarea lui închidea aplicația, iar un link pe care nicio aplicație nu îl poate deschide e
  semnalat în loc ca aplicația să se închidă.
- [Android] O conectare, o reîmprospătare, o ieșire din cont sau o citire a portofelului anulată nu
  mai e prezentată ca eșec.
- [Android] Notificarea VPN-ului rămâne în pas cu conexiunea, iar aplicația rămâne receptivă:
  notificarea, reconectarea și verificarea revocării nu mai rulează pe firul principal.
- [Android] VPN-ul e declarat fără tarifare pe trafic, astfel încât aplicațiile urmează tarifarea
  rețelei de dedesubt în loc să trateze orice conexiune ca tarifată.
- [Android] O frază de recuperare care nu a putut fi salvată nu mai e confundată cu una invalidă.
- [Android] Zilele rămase din bannerul de expirare sunt numărate cu formele de plural ale fiecărei
  limbi.
- [Android] Titlurile de ecran și de secțiune sunt marcate ca titluri pentru TalkBack, iar comenzile
  ecranului principal cresc odată cu dimensiunea fontului.
- [Android] Căutarea de locații nu mai redesenează toată lista la fiecare tastă.
### Securitate
- [Windows, macOS, Linux] Trecerea la Electron 45.3.3 și la corecțiile lui de securitate.
- [Windows, macOS, Linux, Android] Fraza de recuperare a acestui dispozitiv e ștearsă la o
  deconectare făcută de pe alt dispozitiv doar dacă contul a semnat-o. Altfel fraza rămâne pe
  dispozitiv, iar aplicația spune asta.
- [Windows, macOS, Linux, Android] Fiecare inițiere de conexiune e legată de momentul în care e
  făcută, ca să nu poată fi folosită din nou mai târziu.
- [Windows, macOS, Linux] Cheia post-cuantică a unui server e folosită doar dacă semnătura
  serverului o acoperă.
- [Windows, macOS, Linux] Fereastra nu apare în capturile de ecran cât timp fraza de recuperare e
  afișată, iar o frază copiată e ștearsă din clipboard chiar și după închiderea ecranului ei.
- [Windows, macOS, Linux] CLI citește fraza de recuperare fără ecou sau de la intrarea standard,
  niciodată ca argument, și afișează o frază doar într-un terminal, cu excepția unei cereri
  explicite.
- [Android] Cuvintele de recuperare rămân ascunse până sunt dezvăluite, fraza se tastează pe o
  tastatură care nu o învață, iar o frază copiată e ștearsă când aplicația revine după ce minutul ei
  a expirat.
- [Windows, macOS, Linux] Internetul rămâne blocat când serviciul se blochează sau regulile lui de
  firewall sunt eliminate: blocarea se ridică doar printr-o resetare explicită. Pe macOS regulile
  sunt aplicate din nou când sistemul le pierde.
- [Windows, Linux] Serverele DNS din afara rețelei locale sunt accesate doar prin tunel, iar
  adresele private sunt blocate în tunel, cu excepția plajei serverului însuși.
- [Windows, macOS, Linux] Blocarea rămâne când o actualizare eșuează în modul de blocare, iar
  protecția de actualizare se păstrează după o repornire pe Linux și Windows.
- [Windows, macOS, Linux, Android] Cea mai nouă versiune văzută e reținută de la o pornire la alta,
  ca o actualizare mai veche să fie refuzată.
- [Windows, macOS, Linux] Actualizările sunt verificate cu cheia de semnare a propriului canal,
  programele de instalare se descarcă doar prin HTTPS cu TLS 1.2 sau mai nou, iar cele rămase de la
  o rulare anterioară sunt șterse.
- [Windows, macOS, Linux] Serviciul e rezervat propriilor utilizatori: socketul lui de control stă
  într-un director privat și aplicația se conectează doar la unul servit de sistem sau de același
  utilizator, celelalte conturi nu mai văd porturile redirecționate sau adresa API, jurnalele și
  fișierele de stare pot fi citite doar de administratori, iar fiecare conexiune la serviciu e
  limitată.
- [Windows, macOS, Linux] Conexiunile HTTPS ale serviciului au încredere doar în rădăcinile Let's
  Encrypt, nu urmează nicio redirecționare și nu folosesc niciun proxy, metoda de acces la API și
  datele de autentificare ale proxy-ului ei nu mai sunt salvate în cache, iar utilitarele de sistem
  sunt rulate după calea lor completă.
- [Linux] Serviciul și blocantul de la începutul pornirii sunt izolate cu restricțiile systemd pe
  care munca lor le permite.
- [Windows] Jurnalele, rapoartele de blocare și directorul secretelor sunt rezervate
  administratorilor și contului SYSTEM, iar un director atins printr-o joncțiune e refuzat.
- [Windows] Programele sunt compilate cu Control Flow Guard, programul de instalare cu NSIS 3.12,
  iar programul de instalare universal dezarhivat e blocat până când rulează.
- [macOS] Serviciul pornește doar din programul semnat livrat cu aplicația, iar la o actualizare
  vechiul utilitar de instalare rulează dintr-o copie pe care doar sistemul o poate modifica.
- [Windows, macOS, Linux] Fereastra e limitată la pagina aplicației: o politică strictă de
  securitate a conținutului, mesaje acceptate doar de la acea pagină, aplicații Linux lansate cu
  comanda propriei intrări de desktop, iar setările interfeței sunt salvate astfel încât doar
  utilizatorul le poate citi.
- [Windows, macOS, Linux] Adresele de portofel și valorile de mărimea unei chei sunt eliminate din
  rapoartele de problemă, inclusiv din cel colectat de un link de atașare la forum.
- [Windows, macOS, Linux] Adresa primită de tunel nu mai apare în jurnale.
- [Android] Erorile motorului sunt jurnalizate doar după tipul lor, iar linkurile și aplicațiile sau
  site-urile pe care le numesc nu apar în jurnal.
- [Android] Un computer conectat prin depanare USB nu mai poate profila aplicația publicată.

## [1.1.57] - 2026-11-09
### Modificat
- [Windows, macOS, Linux, Android] Redesenarea peisajului de câmpie afișat cât timp VPN-ul este
  deconectat și a vizuinii din primul plan al ecranului de conectare.

## [1.1.56] - 2026-11-03
### Corectat
- [Windows, macOS, Linux] Afișarea portului redirecționat imediat la deschiderea aplicației atunci
  când VPN-ul l-a obținut înaintea ei, ca la pornirea computerului. Portul rămânea ascuns până la
  următoarea schimbare, de obicei o schimbare de țară, deși era deschis.
- [Windows] Returnarea efectivă a portului redirecționat către server la schimbarea țării.
  Returnarea nu ajungea la server, care păstra portul aproximativ treizeci de secunde, iar țara
  următoare îl refuza în acest timp.

## [1.1.55] - 2026-10-29
### Adăugat
- [Windows, macOS, Linux, Android] Vezi dispozitivele conectate la contul tău în Cont, Dispozitive,
  redenumește unul și deconectează unul de pe altul. Un dispozitiv deconectat iese din cont și are
  nevoie de fraza de recuperare ca să se conecteze din nou.
- [Windows, macOS, Linux, Android] Deschide lista dispozitivelor din mesajul de blocare când contul
  are prea multe conexiuni sau acest dispozitiv nu are credențiale de sesiune.
### Corectat
- [Windows, macOS, Linux, Android] Conectare chiar și când un alt dispozitiv al contului folosește
  încă o versiune Warren mai veche de 1.1.36. Acel dispozitiv lua primul credențialele de sesiune
  ale fiecărei ore și lăsa blocate dispozitivele actualizate. Lista dispozitivelor îl arată acum,
  cu sfatul de a-l actualiza.
- [Windows, macOS, Linux, Android] Numește cauza când internetul e blocat pentru că acest dispozitiv
  nu are credențiale de sesiune, în locul unui mesaj generic.

## [1.1.54] - 2026-10-25
### Corectat
- [Windows, macOS, Linux] Anunțarea portului redirecționat și scrierea lui în clientul torrent
  asociat atunci când aplicația se deschide după ce VPN-ul l-a obținut deja, ca la pornirea
  computerului. Ambele așteptau următoarea schimbare de port, de obicei o schimbare de țară.
- [Windows, macOS, Linux] Returnarea portului redirecționat către server la schimbarea țării,
  astfel încât țara următoare acordă același port de la prima cerere în loc să-l refuze întâi, iar
  revenirea la țara anterioară îl regăsește imediat.
- [Windows, macOS, Linux, Android] O nouă cerere imediată atunci când un server refuză un drept de
  port, în loc de două secunde mai târziu.

## [1.1.53] - 2026-10-22
### Corectat
- [Windows, macOS, Linux, Android] Conectarea imediat ce rețeaua revine, atunci când aplicația
  pornește fără rețea, în loc de așteptarea următoarei încercări, cu aproximativ 15 secunde mai
  târziu.
### Securitate
- Preluarea corecțiilor validării certificatelor, care nu mai acordă încredere unor certificate
  intermediare cărora li s-a retras încrederea (rustls-webpki 0.103.16, webpki-roots 1.0.10).

## [1.1.52] - 2026-10-21
### Corectat
- [Windows, macOS, Linux, Android] Port forwarding-ul își regăsește portul ales imediat la
  conectare după o repornire a computerului sau a aplicației, ori după o actualizare. La fiecare pornire, aplicația se
  prezenta serverelor ca un client nou, iar portul rămânea rezervat sesiunii anterioare timp de
  câteva minute.
- [Windows, macOS, Linux] Semnalarea faptului că ceasul dispozitivului este decalat atunci când
  serverele refuză din acest motiv jetoanele de sesiune, în loc de încercări de conectare fără
  sfârșit.

## [1.1.51] - 2026-10-14
### Securitate
- Preluarea corecției bibliotecii TLS împotriva unei retrogradări a negocierii: un răspuns al
  serverului putea face schimbul de chei să treacă de la hibridul post-cuantic la unul clasic
  (rustls 0.23.46).

## [1.1.50] - 2026-10-14
### Adăugat
- [Windows, macOS, Linux] Retragerea dintr-o achiziție în criptomonedă în 14 zile, din ecranul
  Cont: aplicația păstrează achizițiile pe care le-a creditat, trimite o declarație semnată de
  wallet-ul tău și afișează referința, data și suma rambursată.
- [Windows, macOS, Linux] Afișarea notificării de reînnoire cu 30 de zile înainte de fiecare
  scadență, cu suma și cel mai bun tarif, păstrată ca PDF datat în ecranul Cont. O creștere de preț
  este anunțată cu o lună înainte și nu este niciodată încasată fără această notificare.

### Modificat
- Conectarea se face mereu cu jetoane anonime: serverul de ieșire nu află niciodată ce cont este
  conectat. Un dispozitiv fără jeton pentru perioada curentă așteaptă jetoane noi în loc să se
  conecteze cu semnătura wallet-ului.
- [iOS] Ștergerea contului dezleagă mai întâi pseudonimul de pe forum de wallet.
- Actualizarea bibliotecii QUIC la ultima versiune, cu corecțiile ei de securitate.
- Eliminarea cuvintelor „anonim" și „de neurmărit" din aplicație acolo unde exagerau serviciul.

## [1.1.48] - 2026-10-13
### Reparat
- [Windows, macOS, Linux, Android] Repară port forwarding-ul refuzat timp de câteva minute după o
  instalare nouă sau o pornire fără rețea: o cerere de autorizare de port eșuată e reluată acum
  după câteva secunde, nu după zece minute.

## [1.1.47] - 2026-10-07
### Adăugat
- [Windows] „Niciodată fără VPN” pe ruta unei aplicații în Rutarea aplicațiilor: aplicația nu are
  internet ori de câte ori VPN-ul nu o transportă, inclusiv deconectat și cu Warren VPN închis sau
  oprit. Aplicațiile blocate au un lacăt, iar ecranul principal arată câte așteaptă VPN-ul.
- [Android] „Niciodată fără VPN” pe ruta unei aplicații. Cât timp Warren este aplicația VPN a
  dispozitivului, aplicațiile blocate nu au internet fără VPN, de la pornire, iar celelalte își
  păstrează conexiunea.
- [Linux] „Deschide, niciodată fără VPN” pe ruta unei aplicații: aplicația deschisă astfel nu are
  internet cât timp VPN-ul e oprit, până când e închisă.
- [Windows, macOS, Linux, Android] Un peisaj al Franței și unul al României pe ecranul de
  conectare când ieșirea e în acea țară, iar peisajul implicit de câmpie e redesenat.

### Reparat
- [Windows] Repară resetarea firewall-ului rulată de dezinstalare și de instrumentul de recuperare,
  care elimina regulile și apoi se oprea cu o eroare, așa că dezinstalarea o înregistra ca eșuată.

## [1.1.46] - 2026-09-30
### Reparat
- [Windows, macOS, Linux] Port forwarding-ul, tokenurile de sesiune și ecranul contului funcționează
  și pe un computer al cărui ceas are o abatere de peste un minut: fiecare cerere semnată ia acum
  ceasul serverelor de la primul refuz, iar raportul de problemă arată abaterea ceasului.
- [Android] Port forwarding-ul, tokenurile de sesiune și ecranul contului funcționează și pe un
  dispozitiv al cărui ceas are o abatere de peste un minut: fiecare cerere semnată ia acum ceasul
  serverelor de la primul refuz întâlnit.
- [Windows, macOS, Linux] Aplicația spune că ceasul acestui computer nu e corect, cu câte secunde
  și în ce sens, când serverele refuză port forwarding-ul din acest motiv, în loc să spună că
  drepturile de port s-au epuizat.
- [Android] Aplicația spune că ceasul acestui dispozitiv nu e corect, cu câte secunde și în ce
  sens, când serverele refuză port forwarding-ul din acest motiv, în loc să spună că drepturile de
  port s-au epuizat.
- [Android] Aplicația se conectează pe o rețea mobilă doar IPv6, printr-un server de intrare care
  răspunde pe IPv6. Aplicația lua primul server de intrare din listă oricare ar fi locația aleasă,
  iar acel server răspunde doar pe IPv4, deci conexiunea nu se putea deschide.
- [Windows, macOS, Linux] Aplicația alege un server de intrare pe care rețeaua folosită îl
  poate atinge, adică pe o rețea doar IPv6 un server care răspunde pe IPv6.
- [Android] Aplicația spune că niciun server de intrare nu e accesibil pe această rețea când acesta
  e motivul pentru care internetul e blocat, cu un titlu de notificare propriu. Mesajul nu mai
  afirmă că serverele de intrare răspund doar pe IPv4 și propune altă țară de intrare sau altă
  locație.
- [Android] Raportul de problemă nu mai conține numele serverului de intrare, care apărea în
  liniile jurnalului de sistem ale conexiunii securizate. Raportul arată acum tipurile de adresă
  oferite de serverele de intrare, pe cele pe care le poartă rețeaua și felul în care a eșuat
  ultima încercare de conectare.
- [Android, Windows, macOS, Linux] Anunțul de actualizare al unei versiuni beta deschide pagina de
  descărcare a site-ului beta, iar pe cea a site-ului de producție doar o versiune de producție.
- [Windows, macOS, Linux, Android] Rutare aplicații spune că rețeaua folosită nu ajunge la niciun
  server de intrare când acesta e motivul pentru care ruta unei aplicații nu poate funcționa.

## [1.1.45] - 2026-09-30
### Reparat
- [Linux] Rețeaua Tailscale rămâne accesibilă cât timp VPN-ul este conectat, ca pe macOS. Traficul
  tailnet intra în tunelul VPN și era blocat acolo; interfața Tailscale îl transportă acum, inclusiv
  când Tailscale pornește după VPN, iar celelalte rețele rămân blocate.
- [Windows] Traficul unei rețele Tailscale nu mai este blocat pe adaptorul Tailscale cât timp VPN-ul
  este conectat. Conexiunea Tailscale către releele sale contează în continuare drept trafic în afara
  VPN-ului.

## [1.1.44] - 2026-09-29
### Adăugat
- [Windows, macOS, Linux, Android] O temă luminoasă și o setare Temă în setările interfeței: Sistem,
  Întunecată sau Luminoasă. Sistem urmează setarea luminoasă sau întunecată a dispozitivului și
  rămâne întunecată când dispozitivul nu indică niciuna.

### Modificat
- [Windows, macOS, Linux, Android] Ecranul de conectare este redesenat. Cardul de conexiune,
  bannerul BETA și etichetele de rețea sunt opace în loc să lase peisajul să se vadă prin ele,
  starea apare în somon cât timp ești vizibil și în verde după conectare, Conectare este verde
  închis și Deconectare roșu cărămiziu, iar bannerul BETA rămâne mereu pe un singur rând.

## [1.1.43] - 2026-09-29
### Reparat
- [macOS] Rețeaua Tailscale rămâne accesibilă cât timp VPN-ul este conectat. Fiecare pachet către
  un dispozitiv Tailscale era blocat. Interfața Tailscale trece acum, inclusiv când Tailscale
  pornește după VPN; celelalte rețele rămân blocate.

## [1.1.42] - 2026-09-29
### Reparat
- [Windows, macOS, Linux, Android] Conexiunile pe care o aplicație le deschisese înainte de
  conectarea VPN-ului eșuează imediat, iar aplicația le redeschide prin VPN. Rămâneau blocate fără
  nicio eroare până când aplicația renunța, așa că imediat după conectare paginile și apelurile deja
  deschise nu se mai încărcau, ca și cum n-ar fi existat internet.

## [1.1.41] - 2026-09-29
### Modificat
- [Windows, macOS, Linux, Android] Cele trei file din Rutare aplicații devin o singură listă de
  reguli: alegi o aplicație, apoi o trimiți prin VPN, prin VPN dintr-o altă țară sau fără VPN. Un
  comutator deasupra listei stabilește pe unde trec celelalte aplicații, prin VPN sau fără VPN
  (fostul VPN selectiv). Nu mai trebuie activat nimic: o rută se aplică de îndată ce o aplicație o
  folosește și se oprește odată cu ultima ei aplicație.
- [Windows, macOS, Linux] W-ul Warren apare în bara de sistem și în bara de meniu în locul
  lacătului. Se umple pe măsură ce VPN-ul se conectează, iar punctul de notificare stă între
  urechile lui.
- [Windows, macOS, Linux] Lista de rețele din Partajarea rețelei locale se strânge într-un rând care
  arată câte rețele sunt partajate, iar opțiunile de versiune IP într-un rând care arată alegerea
  curentă.
- [Windows] Driverul de split tunneling trece la versiunea 1.3.0.0.

### Reparat
- [Linux] Traficul rămâne blocat când daemonul repornește și când se oprește cu Mod Blocare
  activ. Blocarea era ridicată la ieșirea daemonului, așa că `systemctl restart warren-daemon`
  lăsa traficul să iasă neprotejat și lăsa VPN-ul deconectat. Blocajul care rulează la pornirea
  sistemului, înaintea daemonului, îi predă acum blocarea în același fel.
- [macOS] Traficul rămâne blocat când daemonul se oprește cu Mod Blocare activ, ca pe Linux.
- [macOS] Un Warren VPN instalat lângă Warren VPN Beta rămâne pe loc când aplicația Beta e ștearsă,
  iar blocarea lăsată de aplicația ștearsă e ridicată. Mac-ul rămânea offline, iar cealaltă
  instalare era ștearsă odată cu ea.
- [Windows, macOS, Linux, Android] Conectarea se face cu aproximativ patru secunde mai repede după
  pornirea aplicației când un alt dispozitiv al aceluiași portofel, pe o versiune mai veche, a luat
  deja jetoanele de conectare curente. Prima conexiune aștepta jetoane pe care serverul le dăduse
  acelui dispozitiv.
- [Android] VPN-ul revine după o actualizare a aplicației când VPN activ permanent e dezactivat.
  Actualizarea oprea VPN-ul, iar acesta rămânea oprit.
- [Windows] Mașinile virtuale Hyper-V și WSL sunt blocate cât timp VPN-ul se deconectează sau se
  reconectează. Traficul lor putea ieși în afara VPN-ului în acel moment.
- [Windows] Golirea cache-ului DNS are 10 secunde înainte de a renunța, ca să nu mai eșueze pe un
  calculator încărcat.

### Securitate
- [Windows, macOS, Linux] Sesiunile TLS nu mai sunt reluate în conexiunile către serverele Warren,
  ca un server să nu poată lega o conexiune a aplicației de următoarea.
- [Windows] O conexiune la daemon e refuzată când named pipe-ul lui nu aparține unui administrator.
  Rezultatul acestei verificări era ignorat, așa că un program fără privilegii se putea da drept
  daemon.
- [macOS] Dezinstalarea pe care daemonul o pornește ca root când aplicația e ștearsă nu mai rulează
  nimic din pachetul aplicației.
- [Linux] `warren-exclude` și `warren-include`, care rulează cu drepturi ridicate, ignoră căile de
  cgroup setate în mediu și refuză o cale din afara unui sistem de fișiere cgroup.

## [1.1.40] - 2026-09-28
### Reparat
- [Windows, macOS, Linux] Aplicația menține blocat un dispozitiv revocat atunci când pornește cu
  conectarea automată activă sau restabilește tunelul după o oprire neașteptată, așa cum face când
  dispozitivul este revocat în timpul unei conexiuni. Înainte se deconecta și lăsa traficul să
  treacă neprotejat. O blocare pentru un dispozitiv sau un acces revocat apare acum ca ACCES
  REVOCAT în aplicație și în `warren status`, împreună cu modul în care poate fi ridicată.
- [Windows, macOS, Linux] Aplicația spune când ieșirea din cont este refuzată pentru că VPN-ul nu
  s-a deconectat la timp și îți propune să încerci din nou. Înainte nu afișa nimic, iar contul
  rămânea autentificat.

## [1.1.39] - 2026-09-28
### Reparat
- [Android] Deconectează VPN-ul la ieșirea din cont. Tunelul rămânea deschis după ștergerea
  portofelului și transporta în continuare traficul, în timp ce aplicația arăta ecranul de
  autentificare. Dacă VPN-ul nu se oprește în 15 secunde, portofelul este păstrat și aplicația
  îți cere să încerci din nou.
- [Windows, macOS, Linux] Aplicația refuză conectarea cât timp niciun cont nu este autentificat și
  spune asta în CLI. După `warren account logout`, aplicația se putea conecta în continuare cu
  fraza de recuperare pe care o păstrează. Ieșirea din cont deconectează acum mai întâi VPN-ul și
  închide sesiunea contului abia după ce tunelul s-a oprit. Dacă tunelul nu se oprește la timp,
  contul rămâne autentificat, iar CLI-ul semnalează o eroare.
- [Windows, macOS, Linux] Aplicația închide conexiunile la server la deconectare. Acestea rămâneau
  deschise până la 15 secunde după ce aplicația afișa „Deconectat”.
- [Windows, macOS, Linux] Aplicația refuză conectarea cât timp accesul la cont sau dispozitivul este
  revocat și spune de ce în aplicație și în CLI, cu ziua în care se încheie revocarea. Cât timp
  accesul era revocat, o încercare de conectare bloca tot traficul până la deconectare. Conectarea
  redevine posibilă imediat ce revocarea se încheie.
- [Windows, macOS, Linux] Aplicația nu mai cere serverelor jetoane de conectare, autorizări de port
  forwarding, starea contului sau coduri de campanie cât timp niciun cont nu este autentificat. După
  `warren account logout`, care păstrează fraza de recuperare, aceste cereri continuau în fundal.
  Ele se reiau la următoarea autentificare.
- [Windows, macOS, Linux] `warren account get` spune acum că dispozitivul este deconectat de la cont
  și că fraza de recuperare este păstrată, după o ieșire din cont care o păstrează. Afișa că pe
  dispozitiv nu există nicio identitate.
- [Windows, macOS, Linux] Aplicația afișează imediat starea reală a conexiunii când o conectare este
  refuzată, în loc să arate conectarea în curs timp de trei secunde.
- [Windows, macOS, Linux, Android] Aplicația pornește o estimare nouă a vitezei când dispozitivul
  trece pe altă rețea, în loc să o refolosească pe cea măsurată pe rețeaua anterioară.

## [1.1.38] - 2026-09-28
### Adăugat
- [Android] Adaugă „Țară per aplicație” în Rutare aplicații, ca pe desktop: fiecare aplicație aleasă
  iese spre Internet printr-un exit din propria țară sau propriul oraș, în timp ce toate celelalte
  aplicații păstrează conexiunea principală. Țara se alege din eticheta de pe rândul aplicației, iar
  rândul arată dacă legătura ei e activă și adresa sub care apare aplicația. Schimbarea unei țări nu
  reconectează VPN-ul. Rulează în același timp câte admite serverul, o țară peste acest număr
  așteaptă să se elibereze o rută, iar o aplicație a cărei țară nu poate fi atinsă e blocată în loc
  să fie trimisă pe altă cale. Ecranul de conectare arată câte aplicații sunt în alte țări. Necesită
  Android 10 sau mai nou.
- [Android] Aplicația cere confirmare înainte ca o țară să facă din aplicația ei singura care
  folosește VPN-ul. Cât timp „VPN selectiv” e activat, dar niciuna dintre aplicațiile lui nu e pe
  dispozitiv, toate aplicațiile folosesc VPN-ul, iar o țară aleasă pentru o aplicație le-ar scoate
  pe toate celelalte din el: Rutare aplicații spune acum acest lucru și așteaptă răspunsul tău.

### Modificat
- [Windows, macOS, Linux] Lista de rețele a Partajării rețelei locale e tradusă în toate cele 23 de
  limbi.
- [Android] Nota de confidențialitate numește Rutarea aplicațiilor în toate limbile, acolo unde
  încă vorbea de split tunneling.

### Reparat
- [Windows, macOS, Linux, Android] Aplicația spune că acest cont folosește deja numărul maxim de
  dispozitive simultane când serverul refuză încă unul, în loc să anunțe că abonamentul a expirat.
- [Windows, macOS, Linux, Android] Aplicația spune că acest cont folosește deja numărul
  maxim de dispozitive simultane când celelalte dispozitive ale lui ocupă toate conexiunile la care
  are dreptul, în loc să anunțe că abonamentul a expirat. Pe un server încă neactualizat, aplicația
  o spune când știe că abonamentul e încă activ.
- [Windows, macOS, Linux, Android] Conexiunile deschise ale unei aplicații a cărei țară se schimbă
  în timpul conexiunii, sau care primește ori pierde o țară, sunt resetate, ca aplicația să se
  reconecteze imediat prin noua rută. Înainte, conexiunile ei rămâneau blocate: un browser aștepta,
  inclusiv rezolvarea numelor, până era repornit.
- [Android] Traficul tuturor aplicațiilor continuă cât timp „Țară per aplicație” află ce
  aplicație a deschis o conexiune nouă. Căutarea întreabă sistemul o dată pe conexiune și bloca
  până acum tot tunelul între timp, iar o rafală de conexiuni noi ducea la pauze de până la o
  secundă.
- [Linux] Ajungi la rețeaua locală cât timp ești conectat, cu Partajarea rețelei locale pornită:
  routerul, imprimantele și celelalte dispozitive, precum și rețelele adăugate în listă pe care
  computerul le atinge direct sau printr-o rută statică, prin IPv4 și IPv6. Firewallul lăsa
  traficul să treacă, dar rutele îl trimiteau în VPN, unde nu răspundea nimic. Oprirea partajării
  sau modificarea listei se aplică fără reconectare, iar adresele VPN-ului rămân în VPN orice ai
  partaja.
- [Windows, macOS, Linux] Aplicațiile trimise în altă țară își primesc ruta de la prima conectare
  după o instalare nouă. Prima reîmprospătare a tokenurilor eșua cât timp VPN-ul se conecta, iar
  aceste aplicații rămâneau blocate până la reconectarea următoare.
- [Windows, macOS, Linux] O aplicație căreia i s-a ales un oraș e rutată și când conexiunea
  folosește două salturi, ca pe Android. Orașul alege doar exit-ul, iar conexiunea poate intra
  oriunde poate intra conexiunea principală; înainte aplicația rămânea blocată dacă niciun server
  de intrare nu se afla chiar în acel oraș.
- [Android] Aplicația cere confirmare înainte ca activarea „Țară per aplicație” să facă din
  aplicațiile cu o țară singurele care folosesc VPN-ul. Cât timp „VPN selectiv” e activat, dar
  niciuna dintre aplicațiile lui nu e pe dispozitiv, toate aplicațiile folosesc VPN-ul, iar
  activarea „Țară per aplicație” cu țări deja salvate îl restrângea la acele aplicații fără niciun
  avertisment.
- [Android] Aplicațiile trimise în altă țară își primesc ruta la o secundă sau două după prima
  conectare. Prima reîmprospătare a tokenurilor nu putea ajunge la server cât timp VPN-ul se
  conecta, așa că aceste aplicații așteptau până la un minut, iar dincolo de două, până la
  reconectarea următoare.
- [Android] VPN-ul rămâne conectat când serverul mută conexiunea pe o altă adresă din tunel.
  Aplicația întrerupea conexiunea și se reconecta; un port redirecționat e acum cerut din nou pe
  noua adresă.

## [1.1.37] - 2026-09-27
### Adăugat
- [macOS, Linux] Alege rețelele pe care Partajarea rețelei locale le lasă să treacă, în rândul ei
  din setări, ca pentru serverele DNS personalizate, sau cu `warren lan networks add`, `remove` și
  `reset`. Lista pornește de la intervalele private obișnuite. O rețea mai largă decât un /8 în IPv4
  sau un /7 în IPv6, ori una care ar ajunge la IPv4 ocolind VPN-ul, este refuzată.

### Modificat
- [Windows, macOS, Linux] Oferă tuturor rândurilor din lista de locații același aspect, inclusiv
  celor Recente și listelor personalizate: steagul rotund, numele, încărcarea unui singur exit și un
  buton discret la capătul rândului, deschis și printr-un clic dreapta, care adaugă locul într-o
  listă sau îl scoate de acolo ori creează o listă nouă care îl conține deja. Locul selectat se
  recunoaște după culoarea numelui și un inel în jurul steagului, fără o bifă care să împingă
  numele. O listă goală nu mai este afișată.
- [Android] Toate rândurile selectorului de locație au aceeași formă, inclusiv cele recente și
  listele personalizate: steagul rotund, numele deasupra țării, încărcarea unui singur exit și un
  buton de meniu discret, deschis și printr-o apăsare lungă, care adaugă locația într-o listă sau o
  scoate imediat, ori creează o listă nouă care o conține. Locația selectată se recunoaște după
  numele verde și inelul verde din jurul steagului. O listă goală nu mai apare în selector.

### Reparat
- [macOS] Comutatorul „Deschide aplicația din bara de activități” rămâne în setările interfeței cât
  timp e activat, astfel încât o aplicație desprinsă de o versiune de dezvoltare poate fi fixată la
  loc.
- [Windows, macOS, Linux, Android] O încărcare mare continuă să curgă când conexiunea e saturată și
  un trafic mai ușor trece pe lângă ea. Aplicația trimitea unele pachete atât de în urma celorlalte
  încât serverul le arunca drept reluări.

## [1.1.36] - 2026-09-27
### Adăugat
- [Windows, macOS, Linux] Split tunneling devine Rutare aplicații, cu trei file. „Fără VPN” ține
  aplicațiile alese în afara VPN-ului, ca înainte. „Țară per aplicație” trimite fiecare aplicație
  aleasă spre Internet printr-un exit din propria țară sau propriul oraș, în timp ce toate celelalte
  aplicații păstrează conexiunea principală. Numărul de țări sau orașe nu e fix: rulează în același
  timp câte admite serverul (o rută nu mai consumă un token de sesiune acolo unde serverul oferă
  asta, iar unde nu, rulează două deodată), o țară peste acest număr așteaptă să se elibereze o
  rută, iar o aplicație a cărei țară nu poate fi atinsă e blocată în loc să fie trimisă pe altă
  cale. „VPN selectiv” pune în VPN doar aplicațiile alese și lasă restul sistemului pe conexiunea
  obișnuită. „Fără VPN” și „VPN selectiv” se înlocuiesc reciproc; „Țară per aplicație” funcționează
  cu oricare. `warren app-routing` face același lucru dintr-un terminal.
- [Windows] Oferă „VPN selectiv”.
- [Linux] Oferă „VPN selectiv” pentru aplicațiile deschise prin `warren-include`, pe sistemele cu
  cgroup v2 și nftables. O țară per aplicație funcționează pentru aplicațiile al căror program poate
  fi identificat, iar lista de aplicații spune de ce una nu poate primi o țară (o aplicație Flatpak
  sau Snap, sau un script).
- [macOS] Face „Fără VPN” și „VPN selectiv” disponibile într-o aplicație semnată cu un Developer ID,
  pe macOS 13 sau mai nou, după acordarea opțiunii „Acces complet la disc”. Aplicația beta nu este
  semnată astfel: cele două rămân indisponibile în ea, iar vederea Rutare aplicații spune acest
  lucru. „Țară per aplicație” nu are nevoie nici de această semnătură, nici de „Acces complet la
  disc”.
- [Android] Adaugă „VPN selectiv” lângă „Fără VPN”: doar aplicațiile alese folosesc VPN-ul și rămân
  blocate cât timp VPN-ul e oprit. Când niciuna dintre aplicațiile alese nu e instalată, toate
  aplicațiile folosesc VPN-ul până când alegi una.
- [Android] Vezi avertismentele înregistrate pe contul tău când un port redirecționat e închis după
  o raportare de abuz: o notificare pentru fiecare avertisment, un banner cu referința dosarului
  care deschide pagina despre contestare, și lista completă în ecranul port forwarding cu adresa la
  care să scrii. Avertismentele apar imediat ce actualizarea de server corespunzătoare e activă.
- [Android] Vezi revocarea contului, cu ziua în care se încheie când există una, imediat ce
  aplicația află de ea, în loc să încerce un exit după altul. Conexiunea se oprește și nu mai
  reîncearcă până la sfârșitul revocării.
- [Android] Află de ce serverul a refuzat un port redirecționat, niciun drept de port disponibil
  sau refuzat, iar aplicația cere din nou automat, în loc să se oprească pe un eșec generic.
- [Windows, macOS, Linux] Aplicația se afișează de la dreapta la stânga în arabă și persană:
  textele, listele, comutatoarele, dialogurile și navigarea se citesc de la dreapta, iar adresele
  își păstrează ordinea de la stânga la dreapta.
- [Windows, macOS, Linux] Araba, persana și ucraineana apar în lista de limbi. Până acum se puteau
  alege doar prin limba sistemului.
- [Android] Afișează încărcarea fiecărui exit pe un singur rând de text mic, pe cardul de conexiune
  și în lista de locații: un inel, procentul de îndată ce exit-ul e destul de aglomerat ca să-l
  arate, numărul de persoane și, în lista de locații, viteza de descărcare. Lista de locații începe
  fiecare locație cu steagul țării, iar o țară cu un singur exit e un singur rând care se selectează
  direct.

### Modificat
- [Windows, macOS, Linux] Afișează încărcarea fiecărui exit pe un singur rând de text mic: un
  inel, procentul de îndată ce exit-ul e destul de aglomerat ca să-l arate, numărul de persoane și,
  în lista de locații, viteza de descărcare. Lista de locații arată steagul fiecărei țări, deschide
  o țară doar când are mai multe exit-uri și ascunde secțiunile goale; listele personalizate se
  creează din meniul ei. Vizualizarea Rețeaua Warren și panoul live din detaliile conexiunii au
  dispărut, iar cardul de conexiune extins derulează în loc să depășească marginea de sus a
  ferestrei.
- Numește revocare blocarea unui cont și avertisment fiecare raportare de abuz înregistrată
  pentru un port redirecționat, cuvintele folosite de condițiile publicate.
- [Windows, macOS, Linux] Setările se salvează în formatul versiunea 17, care conține Rutare
  aplicații. Aplicațiile excluse din VPN trec în „Fără VPN”.
- [Windows, macOS, Linux] Toate textele aplicației care rămăseseră în engleză sunt traduse, în toate
  cele 23 de limbi.
- [Android] Ecranul de split tunneling se numește Rutare aplicații în toate limbile, ca pe desktop.

### Reparat
- Porturile redirecționate rămân active după repornirea aplicației, o actualizare sau repornirea
  calculatorului. Fiecare dispozitiv derivă drepturile de port din portofel, așa că o repornire
  primește înapoi aceleași drepturi în loc să rămână fără ele până la două zile, iar o regulă
  refuzată de server trece pe un drept liber.
- [Windows] Repară „Fără VPN” în aplicația beta, care refuza să pornească cu „The sublayer does not
  exist”.
- Tokenurile de sesiune anonime sunt împărțite între dispozitivele aceluiași portofel. Fiecare
  dispozitiv derivă aceleași tokenuri din portofel, așa că un al doilea dispozitiv se conectează cu
  ele în loc să revină la o autentificare care identifică portofelul față de exit, iar o reconectare
  nu mai consumă un token.
- [Windows, macOS, Linux] Păstrează un voucher cumpărat pe care un cont revocat nu l-a putut
  folosi, spune de ce și nu mai întreabă serverul iar și iar. Voucherul rămâne valabil după
  revocare. Nici celelalte refuzuri care nu spun nimic despre voucher (prea multe încercări) nu
  îl mai șterg.
- [Windows, macOS, Linux] Nicio reînnoire automată nu se încasează cât timp contul e revocat,
  iar vederea contului o spune.
- [Android] Păstrează un voucher cumpărat pe care un cont revocat nu l-a putut folosi, arată
  revocarea cu ziua în care se încheie când e cunoscută și nu mai întreabă serverul. O eroare a
  serverului nu mai șterge un voucher cumpărat.
- [Windows, macOS, Linux] Păstrează un voucher cumpărat pe care revocarea l-a refuzat și după o
  repornire a aplicației sau a serviciului, sigilat de keychain-ul sistemului, și îl folosește
  singur la sfârșitul revocării, inclusiv când aceasta pur și simplu expiră. E șters doar după
  ce e folosit sau refuzat definitiv (necunoscut, deja folosit sau expirat). Fără keychain (Linux
  fără keyring), e păstrat doar pe durata sesiunii, niciodată scris în clar.
- [Windows, macOS, Linux] Textul unui refuz al serverului nu mai apare în mesajele de eroare și
  în jurnalele serviciului.
- [Android] Păstrează un voucher cumpărat pe care revocarea l-a refuzat și după o repornire a
  aplicației, sigilat de o cheie din Android Keystore, și îl folosește singur la sfârșitul
  revocării sau la repornirea aplicației. E șters doar după ce e folosit sau refuzat definitiv.
- [Windows, macOS, Linux] În persană apare numărul real de zile, luni și aplicații: fiecare durată
  apărea ca „1 zi”.

## [1.1.35] - 2026-09-25
### Adăugat
- [Linux] Instalează actualizările din aplicație, ca pe Windows și macOS. Aplicația descarcă
  noua versiune, o verifică cu manifestul de actualizare semnat, o predă managerului de pachete
  al distribuției (apt, dnf, zypper sau pacman) și repornește cu noua versiune. `warren upgrade`
  face același lucru dintr-un terminal.
- [Windows, macOS, Linux] Vezi cât de încărcată e rețeaua Warren: un inel de sarcină și numărul de
  persoane de pe fiecare exit în lista de locații și pe cardul de conexiune, plus o nouă vedere
  Rețeaua Warren cu totalurile în direct. Cifrele în direct ale unui exit apar doar de la 20 de
  persoane conectate pe el, ca traficul nimănui să nu poată fi izolat. Cifrele apar imediat ce
  actualizarea de server corespunzătoare e activă.
- [Windows, macOS, Linux] Vezi avertismentele înregistrate pe contul tău când un port redirecționat
  e închis după o raportare de abuz: o notificare pentru fiecare avertisment, un banner cu
  referința dosarului și un link pentru contestare, și lista completă în vederea port forwarding.
  După un avertisment pe portul său, clientul torrent nu mai urmează schimbările de port până când
  aplici din nou un port. `warren account standing` afișează avertismentele, iar
  `warren port-forward status` le listează sub porturi. Avertismentele apar imediat ce
  actualizarea de server corespunzătoare e activă.
- [Windows, macOS, Linux] Afișează suspendarea unui cont fără a încerca mai întâi conectarea, cu
  ziua în care se încheie, când există.
- [Windows, macOS, Linux] Spune de ce serverul a refuzat un port redirecționat, niciun drept de port
  disponibil sau refuz, și reîncearcă automat, în loc de un eșec generic.

### Reparat
- [Linux] Repornește aplicația la instalarea unei actualizări pe Arch Linux și derivatele sale, și
  pe un sistem fără comanda `which` (instalări minimale de Fedora și openSUSE). Actualizarea lăsa
  versiunea anterioară să ruleze până la următoarea repornire.

## [1.1.34] - 2026-09-24
### Reparat
- [macOS] Repară actualizarea aplicației de la versiunea 1.1.32, care se oprea cu „Instalarea a
  eșuat". Programul de instalare cerea aplicației care rula să se pregătească de actualizare
  dintr-un cont de la care aplicația nu mai acceptă comenzi și se oprea când aceasta refuza.

## [1.1.33] - 2026-09-24
### Reparat
- [macOS] Repară situația în care VPN-ul apărea Conectat fără acces la internet pe unele Mac-uri,
  cu reconectări în buclă. Pe un Mac cu un alt VPN sau instrument de rețea instalat, conexiunea
  către server poate înceta să mai iasă din computer imediat ce VPN-ul preia traficul. Aplicația
  verifică acest lucru imediat după conectare și trece pe o rută care funcționează, însă verificarea
  lua drept dovadă răspunsurile pe care serverul le repetă singur, așa că nu schimba niciodată ruta.
- [Windows, macOS, Linux] Aplicația nu se mai reconectează la aproximativ 18 secunde după ce se
  conectează pe o rețea liniștită. Considera trafic rămas fără răspuns pachetele pe care ieșirea le
  refuză intenționat și la care nu răspunde niciodată: cele pe care sistemul le trimite singur sau
  ultimele pachete ale conexiunilor deschise înainte de VPN. Fără alt trafic, conchidea că
  conexiunea nu mai funcționează și se reconecta.
- [Windows, macOS, Linux] `warren status -v`, `warren doctor` și indicatorul „Degraded bond”
  marchează ca defecte mai puține căi ale unei conexiuni noi, iar traficul rămâne pe ele. Imediat
  după conectare, ieșirea poate pierde răspunsul la un pachet de test pe drumul de întoarcere, iar
  un singur răspuns pierdut ajungea pentru a marca drept defectă calea pe care plecase testul. Acum
  o cale este marcată doar când două runde de teste la rând o găsesc defectă.

## [1.1.32] - 2026-09-24
### Adăugat
- Cere codul voucherului când `warren account redeem` este rulat fără cod, sau îl citește de pe
  intrarea standard, pentru ca un script să i-l poată transmite. Un cod scris în linia de comandă
  este vizibil pentru toate conturile de pe computer cât timp rulează comanda; comanda îl mai
  acceptă acolo și avertizează.
- Avertizează după o autentificare pe forum când linkul deschis a fost creat pentru o autentificare
  pe alt dispozitiv. Forumul răspunde unui astfel de link cu un cod de introdus în altă parte, ceea
  ce arată exact ca o autentificare pornită de altcineva și trimisă dvs.: aplicația spune acum că
  expeditorul linkului încearcă să se autentifice în locul dvs. și că nu trebuie să-i dați codul.

### Modificat
- Finalizează autentificarea pe forum cu un cod de unică folosință. Browserul care a deschis
  autentificarea trebuie acum să prezinte un cod de 6 cifre înainte ca forumul să-l lase să intre.
  Când aprobați pe același dispozitiv, aplicația deschide acel browser ca să termine singur; după
  un cod QR sau un cod de autentificare introdus în Setări, aplicația afișează codul de introdus pe
  celălalt dispozitiv. Un link trimis de altcineva nu îl mai autentifică pe acela.
- [Windows, macOS, Linux] Doar contul care a configurat Warren pe acest computer, și
  administratorii, pot conecta, deconecta, schimba setările sau folosi portofelul. Celelalte conturi
  de pe același computer văd în continuare dacă VPN-ul este pornit. Aplicația desktop spune când
  Warren aparține altui cont și întreabă din nou în fiecare minut.
- [macOS] Instalează versiunea pentru linia de comandă în `/opt/warren` în loc de `/usr/local`, pe
  care Homebrew îl dă, pe Mac-urile Intel, contului care l-a instalat. Programul de instalare
  refuză un dosar pe care alt cont îl poate modifica și mută o instalare existentă.

### Reparat
- [Windows, macOS, Linux] Se reconectează singură când locația aleasă are din nou o ieșire după o
  mentenanță. Dacă lista de ieșiri descărcată ultima dată de aplicație nu mai conținea niciuna
  acolo, conexiunea rămânea blocată până la un clic din partea dvs.; aplicația descarcă acum lista
  din nou și reîncearcă în fiecare minut.
- [Android] Trece pe altă ieșire imediat ce ieșirea folosită anunță o mentenanță și pe alt server de
  intrare când intrarea unei conexiuni multihop refuză conexiunile noi, în loc să reîncerce același
  server până revine.
- [Android] Spune acest lucru când conexiunea cădea întruna și aplicația a încetat să reîncerce,
  lăsând traficul dvs. să treacă prin rețeaua obișnuită, în afara VPN-ului, și indică Mod Blocare ca
  modalitate de a-l ține blocat. Aplicația afișa un mesaj generic despre o posibilă scurgere de
  trafic de rețea.
- [Windows, macOS, Linux] Părăsește fiecare ieșire care anunță o mentenanță cât timp sunteți
  conectat la ea. După o primă trecere pe altă ieșire, o mentenanță a acesteia lăsa conexiunea pe
  loc până când ieșirea o închidea.
- [Windows, macOS, Linux] Aplică o schimbare de locație sau a setării multihop făcută în timp ce un
  server de intrare refuza conexiunile noi. Conexiunea putea rămâne pe serverele anterioare până la
  următoarea reconectare.
- [Windows, macOS, Linux, Android] Păstrează conexiunea pe o ieșire care anunță o mentenanță când
  locația aleasă nu are altă ieșire. Aplicația o întrerupea și reîncerca acea ieșire, care refuza
  până la repornire: aproximativ două minute fără internet.
- [Windows, macOS, Linux] Trece pe altă ieșire fără întrerupere când ieșirea folosită anunță o
  mentenanță. Firewall-ul bloca noul server, așa că trecerea avea loc abia după ce vechea ieșire
  închidea conexiunea.
- [Windows, macOS, Linux] Conexiunile nu mai pierd pachete și nu se mai blochează după ce se
  stabilesc pe o rețea liniștită. Când computerul nu trimitea nimic în primele secunde, o parte din
  căile paralele pe care o conexiune își împarte traficul încetau să-l mai transmită, fără nicio
  eroare: ping-urile se pierdeau, iar unele conexiuni noi expirau, timp de până la o jumătate de
  oră.
- [Windows, macOS, Linux] `warren status -v`, `warren doctor` și indicatorul „Degraded bond”
  consideră o cale a conexiunii funcțională doar după ce un pachet de test a trecut prin ea.
  Numărau orice cale care primea date, iar o cale care nu transmite nimic primește totuși
  confirmările de primire ale ieșirii.

### Securitate
- [macOS, Linux] Fișierul de setări poate fi citit doar de administratori, iar rapoartele de
  problemă doar de proprietarul lor.
- Aplicația desktop este întărită: nu mai poate fi pornită ca simplu interpretor de scripturi,
  ignoră opțiunile de depanare și de Node din linia de comandă, își încarcă codul doar din propria
  arhivă și, pe macOS și Windows, refuză să pornească atunci când arhiva a fost modificată.
- Actualizează aplicația desktop la Electron 39.8.10, împreună cu componentele gRPC și XML, dincolo
  de vulnerabilitățile publicate.
- [Windows, macOS, Android] Ține codul de autentificare pe forum departe de capturile de ecran și
  de partajarea ecranului cât timp este afișat.
- Nu deschide nicio pagină de autentificare pe forum care aparține altei autentificări decât cea
  aprobată de dvs.
- [Windows, macOS, Linux] Pornește instrumentele de sistem de care depinde conexiunea din locul lor
  fix din sistem, niciodată din calea de căutare a celui care a pornit aplicația.
- [Linux] Rulează un program în afara tunelului doar pentru contul care deține Warren sau pentru
  un administrator.
- [Linux] Doar contul care deține Warren, și administratorii, pot închide conexiunea VPN afișată
  în meniul de rețea al desktopului. Închiderea ei scotea adresa tunelului.
- [Android] Conectează VPN-ul doar la o cerere venită de la aplicația însăși. O altă aplicație
  putea trimite aceeași cerere și conecta VPN-ul.
- [Windows] Linia de comandă vorbește doar cu un canal de gestiune servit de un administrator, iar
  o conexiune de gestiune care tace timp de treizeci de secunde este închisă.
- [macOS] Nu rulează niciodată ca administrator, la o actualizare, instrumentul de configurare al
  versiunii anterioare, decât dacă doar administratorii l-au putut modifica.
- [Windows] Păstrează protecția de actualizare, care rulează ca administrator în timpul unei
  actualizări, într-un dosar pe care niciun alt cont nu îl poate modifica.
- Semnează lista sumelor de control a fiecărei versiuni pentru linia de comandă cu cheia de
  publicare Warren. Scripturile de instalare refuză o descărcare pe care ea nu o garantează, iar
  arhivele înregistrează fiecare fișier ca aparținând contului de administrator.
- [Windows, macOS, Linux] Ține adresa internă a tunelului în afara jurnalelor aplicației.
- Preia un abonament cumpărat din aplicație cu un secret pe care aplicația îl păstrează pentru ea și
  îl trimite doar în cererea care preia voucherul, astfel încât un link de cumpărare văzut de
  altcineva să nu-i mai dea voucherul. Cât timp cumpărarea așteaptă, secretul este sigilat de
  depozitul de chei al sistemului într-un fișier separat și este șters imediat ce voucherul este
  preluat sau după o zi. Pe Linux fără depozit de chei (keyring), rămâne în memorie, iar
  cumpărarea este preluată doar cât timp aplicația rulează. O cumpărare începută cu o versiune
  anterioară și încă în așteptarea plății nu mai este preluată automat.
- [Windows, macOS, Linux] Când tunelul este reconstruit, cere înapoi adresa sa internă anterioară
  doar de la ieșirea care a atribuit-o.
- [Windows, macOS, Linux] Răspunde unui server care refuză conexiunea mutând o conexiune multihop
  pe alt server de intrare pentru aceeași ieșire și reîncercând o conexiune printr-un singur server
  pe același server. Oricine se află pe calea de rețea poate falsifica un astfel de refuz, iar
  folosirea lui pentru a schimba ieșirea îi permitea să ducă conexiunea, refuz după refuz, pe
  ieșirea aleasă de el. Ieșirea se schimbă în continuare de îndată ce anunță ea însăși o
  mentenanță, în interiorul conexiunii criptate.

## [1.1.31] - 2026-09-21
### Adăugat
- Conectare într-o rețea care nu oferă nicio adresă IPv4 dispozitivului dvs. Patru dintre cele
  șase ieșiri răspund acum și pe IPv6, aplicația alege familia de adrese pe care rețeaua dvs. o
  poate atinge cu adevărat înainte de a apela și deschide ambele în firewall. O rețea mobilă doar
  cu IPv6 lăsa aplicația să apeleze o adresă imposibil de atins, cu Kill Switch-ul activ.
- Oferă comenzii de port forwarding o ieșire citibilă de o mașină, pentru ca un script să poată
  conduce un client torrent precum qBittorrent fără să citească textul destinat oamenilor.
  `warren port-forward get --json` și `warren port-forward status --json` afișează un obiect JSON
  pe linie, `status --wait` așteaptă până când portul public este acordat și raportează rezultatul
  prin codul său de ieșire, iar `status --watch --exec` rulează comanda aleasă de tine la fiecare
  schimbare a portului public acordat.
- Copiază portul public acordat din ecranul de port forwarding. Un buton de copiere stă lângă
  fiecare port deschis și pune doar numărul portului în clipboard, gata de lipit în câmpul
  portului de intrare al unui client torrent.
- Te anunță când un port public acordat se deschide, se schimbă sau se închide, printr-o
  notificare de sistem care numește noul port și deschide ecranul de port forwarding. O reînnoire
  care păstrează același port nu spune nimic. Notificarea se poate opri din ecranul de port
  forwarding.
- Publică porturile publice acordate într-un fișier pe care un script îl poate urmări, un port pe
  linie, scris lângă setările aplicației sub numele `forwarded_port` (`~/.config/Warren VPN/` pe
  Linux, `~/Library/Application Support/Warren VPN/` pe macOS, `%LOCALAPPDATA%\Warren VPN\` pe
  Windows). Fișierul se golește cât timp tunelul este oprit și este rescris pe loc, astfel încât o
  urmărire continuă să îl vadă.
- Introdu portul public acordat în clientul tău torrent și păstrează-l acolo. Alege qBittorrent,
  Transmission sau Deluge în ecranul de port forwarding, dă adresa interfeței web și datele de
  autentificare, iar aplicația scrie portul acordat în client prin API-ul acelui client, de
  fiecare dată când serverul de ieșire mută portul. Dezactivează și alegerea aleatorie a portului
  și UPnP din client, care l-ar scoate imediat de pe portul acordat. „Testează conexiunea” arată
  ce a răspuns clientul, iar „Aplică acum” scrie portul curent fără să aștepte. Parola este
  păstrată în seiful sistemului de operare, niciodată în fișierul de setări.
- Leagă ecranul de port forwarding de ghidul de pe site care explică cum se configurează un client
  torrent cu un port acordat.

### Reparat
- Vă spune de ce traficul este blocat când rețeaua dvs. nu poate ajunge deloc la Warren.
  Aplicația aștepta în tăcere o rețea utilizabilă, așa că un telefon cu internet funcțional
  rămânea în spatele Kill Switch-ului fără nicio explicație pe ecran. Acum numește familia de
  adrese lipsă și indică cele două ieșiri: deconectare sau schimbarea rețelei.
- Împiedică o încercare de conectare să rămână blocată douăzeci de secunde pe o rețea care lasă
  tunelul să pornească și apoi îl taie. Aplicația cerea serverului adresa sa și aștepta un răspuns
  care nu venea niciodată, consumând toată încercarea pe această singură așteptare, fără să ajungă
  la momentul în care trece pe TCP. Acum renunță la un răspuns tăcut după șase secunde și trimite
  următoarea încercare direct pe TCP, pe portul 443.
- Păstrează încă un fișier de jurnal pe Android. Redeschiderea aplicației de două ori după o
  conectare eșuată ștergea până acum tocmai urmele pentru care este citit un raport de eroare.
- Oprește cardul de conectare de pe Android din a reveni la verde după ce sistemul a luat VPN-ul.
  Când o altă aplicație ocupa locul VPN-ului în timp ce o conectare era încă în curs, tunelul era
  demontat corect, dar o actualizare de stare deja pornită punea la loc „Conectat” peste o sesiune
  care nu mai exista.
- Afișează notele de versiune ale aplicației instalate în limba în care rulează aplicația. Ecranul
  „Ce este nou” citea un singur fișier, scris în engleză, așa că o aplicație în franceză sau română
  își anunța propriile modificări în engleză. Notele oferite odată cu o actualizare erau deja
  traduse.


## [1.1.30] - 2026-09-12
### Reparat
- Împiedică tunelul să adune câteva secunde de coadă pe un link de trimitere lent. Bufferul de
  trimitere se micșora deja către ceea ce poate duce efectiv conexiunea, dar nu putea coborî
  niciodată sub un prag dimensionat pentru o linie rapidă: pe un upload de aproximativ 1 Mbit/s,
  pragul era deci bufferul și reținea circa nouă secunde de trafic. O conexiune primește acum un
  prag dimensionat pentru un link casnic, ceea ce elimină întârzierea fără să schimbe nimic pe o
  linie mai rapidă.


## [1.1.29] - 2026-09-09
### Adăugat
- Atașează jurnalele aplicației la un raport de eroare de pe forum din Android, pornind de la
  același link al forumului pe care aplicația de desktop îl tratează deja. O cerere de
  consimțământ numește subiectul raportat, arată la cerere exact raportul cenzurat și trimite
  numai după aprobare. Un cod de sesiune luat din acea pagină, tastat unde merge un cod de
  conectare la forum, deschide aceeași cerere în loc să fie citit ca o conectare expirată.
### Reparat
- Afișează pictograma proprie a aplicației în dock-ul și în comutatorul de ferestre GNOME pe o
  sesiune Wayland (Ubuntu 26.04). Aplicația Linux nu își numea niciodată intrarea de desktop față de
  compozitor, așa că GNOME nu putea asocia fereastra cu lansatorul instalat și afișa pictograma
  generică.
- Lasă aplicația să treacă pe transportul TLS-over-TCP în timp ce tunelul este ridicat. Într-o
  rețea care blochează sau omoară UDP, aplicația trebuie să transporte tunelul prin TCP, iar pe
  macOS kill switch-ul permitea numai UDP către releu: rezerva nu putea fi apelată niciodată, iar
  aplicația se reconecta în buclă. Acum ajunge la același releu, pe același port, prin oricare
  dintre cele două protocoale.
- Se reconectează imediat când socketul de transport de pe macOS este măsurat ca gaură neagră chiar
  după conectare, în loc să lase tunelul mort ridicat timp de 30 de secunde. Prima conectare într-o
  rețea pe care aplicația nu a mai văzut-o leagă acest socket de interfața fizică și verifică în
  două secunde că pachetele se întorc; când nu se întoarce nimic, verificarea încheie sesiunea
  imediat, iar reconectarea care urmează folosește ieșirea prin ruta de gazdă deja înregistrată.
  Până acum aceeași constatare aștepta două plase de siguranță de 15 secunde, cu toată mașina
  tăiată de la internet în acest timp.



## [1.1.28] - 2026-09-07
### Modificat
- Folosește mai întâi transportul TLS-over-TCP într-o rețea care lasă tunelul să pornească și apoi
  îl omoară. Unele rețele lasă handshake-ul să treacă și taie sesiunea douăzeci de secunde mai
  târziu, iar aplicația relua cursa UDP la fiecare încercare: se reconecta în buclă fără să
  transporte nimic. După două sesiuni de acest fel la rând, apelează acum transportul TCP primul,
  timp de cincisprezece minute, și revine la UDP imediat ce o sesiune rezistă.
### Reparat
- Activează accesul beta din momentul creării contului, nu doar la finalul asistentului de
  configurare. O primă pornire încheiată înainte de acel pas lăsa toate ecranele să anunțe un cont
  expirat, deși contul nu fusese niciodată înregistrat.
- Păstrează fereastra aplicației pe ecran în timpul primei porniri. Se ascundea imediat ce focusul
  trecea în altă parte, luând cu ea fraza de recuperare și pasul de activare înainte de a putea fi
  citite.
- Nu mai avertiza că un cont beta a expirat când nu a fost niciodată activat. Mesajul se citea ca
  un cont mort și îi trimitea pe utilizatori să dezinstaleze aplicația.


## [1.1.27] - 2026-09-05
### Adăugat
- Publică fiecare instalator și prin BitTorrent. Pagina de descărcare are acum un fișier .torrent
  și un link magnet lângă fiecare fișier, cu seed permanent și tracker anunțat, astfel încât Warren
  să rămână accesibil când serverul de descărcare este blocat.


## [1.1.26] - 2026-09-04
### Modificat
- Dă aplicației beta propriile culori în bara de sistem, orhidee cât timp este deconectată și azur
  cât timp este conectată, astfel încât un computer pe care rulează atât beta cât și versiunea de
  producție să nu afișeze niciodată două pictograme identice.
### Reparat
- [Windows] Repară dispariția pictogramei într-o sesiune de desktop la distanță care reduce numărul
  de culori. Copiile cu număr redus de culori din fișierele de pictograme monocrome erau goale.


## [1.1.20] - 2026-08-25
### Reparat
- [macOS] Rezolvarea numelor nu se mai pierde la fiecare deconectare când o aplicație VPN oprită
  (Tailscale) își lasă în urmă intrarea DNS. Daemonul restaura acea intrare ca DNS original, iar
  resolverul ei mort trecea înaintea celui al rețelei. O intrare DNS al cărei serviciu nu publică
  nicio adresă este acum ștearsă, niciodată restaurată.

## [1.1.17] - 2026-08-16
### Modificat
- [macOS] Încearcă un alt server de intrare când o conexiune nu transportă nimic, iar computerul a
  fost scos din cauză. Când traficul nu mai ajunge la tunel, două lucruri pot explica asta:
  computerul nu trimite, sau acel server anume nu poate fi atins din rețeaua folosită. Aplicația
  trata doar prima situație și reîncerca la nesfârșit același server. Acum verifică dacă propriile
  pachete chiar părăsesc computerul, iar când o fac cere un alt server de intrare în loc să repete
  o încercare care nu poate reuși.
### Reparat
- [macOS] Consemnează ce a măsurat de fapt o conexiune eșuată. Când aplicația raportează că
  traficul nu poate ieși din computer, raportul pe care îl atașează arată acum cât a trimis, cât
  i-a revenit, câte conexiuni erau folosite și dacă sistemul ar scoate traficul propriu al
  tunelului prin interfața de rețea sau l-ar trimite înapoi în tunel. Fără acestea, echipa de
  suport nu putea deosebi un computer care nu mai trimite de o rețea care nu mai transportă, iar
  persoana care raporta problema, cu atât mai puțin.

## [1.1.16] - 2026-08-15
### Reparat
- [macOS] Nu mai lasă un computer fără rezolvare de nume după o deconectare. Când rula un alt VPN,
  aplicația putea înregistra adresa rezolverului privat al acelui VPN ca setare DNS originală a
  computerului, apoi o restabilea la deconectare. Acea adresă moare odată cu programul care o
  deținea, iar setarea în care era scrisă este o configurație de utilizator permanentă pe care
  nicio schimbare de rețea și nicio repornire nu o rescrie, așa că computerul rămânea îndreptat
  spre nimic până la o reconfigurare manuală a DNS-ului. Aplicația recunoaște acum o astfel de
  adresă ca fiind suprascrierea unui VPN, nu o mai înregistrează niciodată ca setare originală și
  o șterge pe cea rămasă, indiferent ce program a lăsat-o.
- [macOS] Nu mai întrerupe o conexiune care funcționează, la o secundă și jumătate după ce se
  stabilește. Aplicația verifică dacă traficul poate ieși din computer prin interfața de rețea pe
  care a ales-o, iar acea verificare număra pachete la care celălalt capăt nu poate răspunde
  niciodată, așa că declara moarte conexiuni sănătoase. Aplicația schimba apoi o rută și reconstruia
  un socket sub tunelul în funcțiune ca să le repare, iar acea schimbare este cea care ucidea
  traficul. Tunelul rămânea conectat fără să transporte nimic și se reconecta la fiecare 15 secunde.
  Verificarea numără acum doar ceea ce poate primi un răspuns și se uită la toate conexiunile
  tunelului, nu mai atinge niciodată un tunel în funcțiune, iar un computer care chiar are nevoie de
  ruta de rezervă o primește înainte de pornirea tunelului, acolo unde funcționează.
- Nu mai propune asistentul de creare a contului cuiva care tocmai a restaurat un cont existent din
  fraza sa de recuperare. Acel cont are deja portofelul și abonamentul, deci asistentul nu are ce să
  configureze. Valabil pentru aplicația de desktop și pentru iOS.
- Nu mai aduce înapoi asistentul după ce a fost terminat sau sărit. La câteva minute după ce
  fereastra este ascunsă, aplicația revine la vizualizarea de pornire, iar acea vizualizare rămânea
  asistentul, care reapărea la fiecare redeschidere.


## [1.1.14] - 2026-08-14
### Reparat
- [macOS] Instalează aplicația pe un computer care nu a avut-o niciodată. Începând cu 1.1.6,
  programul de instalare refuza orice primă instalare cu singurul mesaj „a apărut o eroare la
  rularea scripturilor pachetului”: un pas care protejează actualizările căuta versiunea anterioară
  a aplicației și oprea instalarea când nu o găsea. Actualizarea unei instalări existente nu a fost
  niciodată afectată.
- [macOS] Restabilește accesul la internet când conexiunea nu poate ieși din computer prin
  interfața de rețea aleasă de aplicație. Aplicația reținea că o rută de rezervă fusese pusă fără
  să verifice vreodată că funcționează și păstra acest verdict o săptămână: un computer a cărui
  rută de rezervă era și ea moartă rămânea „Conectat” fără să ajungă nicăieri, reconectându-se la
  fiecare 15 secunde.
- Nu mai întrerupe o conexiune sănătoasă care încă transportă trafic. Verificarea care urmărește un
  server mort își număra eșecurile pe câteva secunde fără să se uite la datele care încă soseau,
  așa că o conexiune la internet saturată era de ajuns pentru a distruge un tunel funcțional și a
  omorî toate cererile în curs.
- Spune ce a eșuat cu adevărat când trimiterea jurnalelor către forumul de asistență nu reușește.
  Toate erorile afișau același mesaj „încercați din nou”, inclusiv cele pe care o nouă încercare nu
  le poate rezolva.


## [1.1.11] - 2026-08-09
### Adăugat
- Adaugă comanda `warren-beta` și pe Windows. macOS și Linux instalează deja linia de comandă sub
  numele propriu mediului, iar Windows cunoștea doar `warren`, așa că niciun nume de comandă nu
  funcționa pe toate sistemele. `warren` continuă să funcționeze pe Windows.

### Reparat
- Limitează în timp verificarea de versiune care precedă fiecare actualizare, astfel încât ecranul
  de actualizare să nu mai poată rămâne blocat la nesfârșit pe „Se începe descărcarea...” la 0%.
  O verificare a cărei conexiune îngheța nu răspundea niciodată: descărcarea pe care o
  condiționează, orice cerere de actualizare și controlul periodic așteptau până la repornirea
  aplicației. Acum renunță după cel mult un minut, iar actualizarea continuă cu ultimele informații
  de versiune cunoscute.
- Reflectă punerea în pauză a descărcării actualizării în ecranul de actualizare chiar și atunci
  când descărcarea nu a început încă. O pauză la 0% anula descărcarea fără să anunțe ecranul, care
  continua să afișeze „Se începe descărcarea...” până la repornirea aplicației.


## [1.1.10] - 2026-08-09
### Reparat
- Elimină la pornire regulile de firewall Warren lăsate pe mașină de un mediu de produs care nu mai
  este instalat. Versiunea 1.1.9 pentru Windows fusese construită cu identificatori interni de
  firewall greșiți: regulile de blocare lăsate de versiunea precedentă în timpul actualizării îi
  erau invizibile, iar calculatorul rămânea fără internet, chiar și cu VPN oprit, până la o
  reparație manuală. Mașinile care se actualizează de la 1.1.9 se repară singure la prima pornire a
  noii versiuni.
- Verifică octet cu octet componenta de firewall a fiecărei versiuni Windows înainte de publicare,
  astfel încât o versiune cu identificatorii altui mediu să nu mai poată fi publicată niciodată.


## [1.1.9] - 2026-08-08
### Adăugat
- Un acces către forumul comunității din antetul aplicației, chiar înainte de a avea un cont pe
  forum. Locul care va găzdui clopoțelul de activitate arată un colac de salvare care deschide
  forumul. După autentificarea acolo, devine clopoțelul. Oprirea notificărilor de forum le
  elimină pe amândouă.
- Publicarea Warren VPN pentru Linux ARM pe 64 de biți. Pachetele `.deb`, `.rpm` și Arch există
  acum și în varianta arm64 alături de x86_64, astfel încât un Raspberry Pi 4 sau 5, un laptop
  ARM sau o instanță cloud ARM instalează aplicația direct în loc să nu aibă nimic de descărcat.
- Publicarea daemonului fără interfață și a liniei de comandă `warren` și pentru Linux ARM pe 64
  de biți, ca scriptul de instalare pentru server să funcționeze pe o mașină ARM.
- Se spune când o cerere de autentificare pe forum vine dintr-un cod QR: browserul autentificat
  este pe alt dispozitiv, iar mesajul precizează să aprobați doar dacă dumneavoastră ați pornit
  acea autentificare.

### Modificat
- O actualizare pornește de la o listă de versiuni adusă chiar în acel moment, nu de la ultima
  verificare. Aplicația reverifică doar la fiecare șase ore, deci o versiune publicată între timp
  era invizibilă: ecranul de actualizare putea propune, descărca și instala o versiune pe care
  canalul o înlocuise deja.

### Reparat
- Nu se mai blochează pe „Pornirea programului de instalare...”. Când o versiune apărea între
  descărcare și pornirea programului de instalare, aplicația abandona instalatorul verificat fără
  să anunțe pe nimeni, iar ecranul de actualizare aștepta la nesfârșit; acum reia singură
  actualizarea către versiunea mai nouă. O pornire eșuată a programului de instalare este acum
  anunțată în loc să nu spună nimic.
- O verificare de versiune care eșuează (offline, gazdă de actualizare inaccesibilă) răspunde cu
  ultimele versiuni cunoscute, în loc să lase ecranul de actualizare să aștepte până la următoarea
  verificare reușită.
- „Descărcare finalizată!” și celelalte texte de progres ale descărcării se afișează în limba
  dumneavoastră. Erau construite înainte de încărcarea traducerilor și rămâneau în engleză
  indiferent de limba aleasă.
- Notele de versiune în franceză și română pentru 1.1.6 până la 1.1.8, afișate în engleză:
  jurnalele traduse se opriseră în tăcere la 1.1.4. O versiune nouă refuză acum să publice note
  netraduse în fiecare limbă livrată, iar intrările deja publicate doar în engleză sunt reparate
  la următoarea publicare.
- Jurnalele aplicației se pot atașa din nou la un raport de eroare de pe forum când raportul este
  mare. Aplicația refuza să semneze orice raport de peste 1 MiB comprimat, în timp ce toate
  celelalte limite din lanț permiteau 12, așa că un raport îngrășat de câteva zile de jurnale
  eșua cu o eroare generică „încercați din nou”.


## [1.1.8] - 2026-08-08
### Adăugat
- Marcarea tuturor notificărilor de forum ca citite, dintr-un buton aflat în partea de sus a
  panoului forumului. Le marchează citite și pe forum, așa că propriul lui contor urmează.

### Modificat
- Închiderea panoului forumului și revenirea la ecranul principal la deschiderea unei notificări,
  în loc să rămână lista în spatele browserului.
- Excluderea insignelor din panoul forumului și din contorul lui. Erau cea mai frecventă
  notificare și singura pe care nu v-o trimite nimeni.
- Actualizarea contorului forumului în momentul în care acționați, nu la următoarea verificare.
  Deschiderea panoului, deschiderea unei notificări sau marcarea tuturor ca citite mută clopoțelul
  și punctul imediat.
- Verificarea activității de pe forum în fiecare minut în loc de cinci, astfel încât ceva citit în
  altă parte dispare de aici mai repede.

### Reparat
- Numărarea notificărilor necitite exact ca forumul, inclusiv excluderea celor al căror subiect a
  fost șters între timp.


## [1.1.7] - 2026-08-08
### Adăugat
- Vă anunță când vi se întâmplă ceva nou pe forumul comunității, printr-o notificare de birou și
  același punct pe care aplicația îl pune deja pe pictograma ei din bara de sistem pentru o
  actualizare. Ambele se sting singure după ce ați citit forumul, oriunde l-ați citit.
- O setare „Notificări de forum”, în setările interfeței, pentru a le opri. Este pornită implicit
  și apare doar după ce aveți un cont pe forum.

### Modificat
- Redesenarea panoului de activitate al forumului. Fiecare notificare este acum propriul ei card,
  cu o pictogramă care deosebește un răspuns de o apreciere dintr-o privire, subiectul, un extras
  din ce s-a scris și cât timp a trecut. Textele lungi nu mai ies din fereastră.

### Reparat
- Afișarea aceluiași număr de notificări necitite ca forumul însuși. Aplicația număra fiecare
  notificare nedeschisă individual, în timp ce forumul nu le mai numără după ce lista a fost
  consultată, așa că aplicația putea anunța trei când nu era niciuna.
- Deschiderea unei notificări de forum direct la mesaj. Un clic rula înainte întreaga
  autentificare prin brokerul de identitate, chiar și când browserul era deja autentificat.
- Vechimea unei notificări nu se mai afișează ca durată negativă. În franceză se afișa „-2 h”
  pentru acum două ore.
- Fiecare tip de notificare de forum spune ce s-a întâmplat de fapt. Reacțiile, subiectele noi
  dintr-o categorie urmărită și rezumatele mesajelor de grup afișau toate „Activitate nouă pe
  forum”.
- Traducerea aplicației în toate limbile livrate. Panoul forumului, notificările lui, linkul
  condițiilor de utilizare și avertismentele redirecționării de porturi apăreau în engleză
  indiferent de limba aleasă.


## [1.1.6] - 2026-08-08
### Adăugat
- Un clopoțel de activitate a forumului în aplicație, cu un panou care listează ce vi se întâmplă
  pe forumul comunității. Contorul vine dintr-un document identic pentru toți clienții, deci
  serverului nu i se cere nimic despre contul dumneavoastră pentru a desena insigna.

### Reparat
- Fereastra aplicației se deschide din nou. 1.1.5 livra o interfață care se bloca la încărcare,
  fereastra rămânea goală și clicul pe pictogramă nu făcea nimic. Acea versiune a fost retrasă.
- Tunelul nu se mai reconstruiește când rețeaua îngheață câteva secunde. Un blocaj scurt (o
  schimbare de Wi-Fi, o legătură saturată, un semnal slab) era de ajuns ca aplicația să decidă că
  serverul nu mai retransmite și să reconstruiască tunelul, ceea ce tăia toate cererile în curs.
  Acum verifică dacă mai ajunge ceva la server înainte de a-l acuza. Un server care chiar a
  încetat să retransmită este detectat la fel de repede ca înainte.
- Calculatorul nu mai rămâne fără internet după o actualizare a aplicației. Actualizarea
  sigilează rețeaua cât timp aplicația este înlocuită, ceea ce este intenționat, dar nimic nu
  ridica acest sigiliu dacă actualizarea eșua pe drum. O protecție eliberează acum mașina singură,
  iar aplicația nu mai așteaptă o jumătate de minut după o căutare de nume pe care propria ei
  protecție o bloca.
- Reconectarea de la sine după o actualizare, în loc de a rămâne blocată până la un clic.


## [1.1.5] - 2026-08-08 [WITHDRAWN]
Această versiune a fost publicată și retrasă în aceeași zi: interfața ei nu se deschidea. Tot ce
conținea este livrat în 1.1.6.

## [1.1.4] - 2026-08-08
### Reparat
- [macOS] Instalarea este posibilă pe Mac-urile Intel. Pachetul macOS era compilat doar pentru
  Apple Silicon deși era publicat ca universal, așa că programul de instalare îl refuza pe orice
  Mac Intel cu „Warren VPN Beta nu poate fi instalat pe acest computer”, indiferent de versiunea
  de macOS.


## [1.1.2] - 2026-08-05
### Reparat
- [macOS] Aplicația contactează din nou API-ul Warren cât timp tunelul este activ. Începând cu
  1.1.0 nu mai putea verifica actualizările, reîmprospăta contul sau reînnoi jetoanele de acces
  odată conectată, iar un abonament activ apărea ca inactiv.

## [1.1.1] - 2026-08-05
### Modificat
- Rafinarea ilustrației din ecranul de conectare: o nouă poziție a lui Bula, încadrare
  descentrată și o linie a solului ajustată.

## [1.1.0] - 2026-08-05
### Adăugat
- Afișarea notelor de versiune ale unei actualizări în limba aplicației, atunci
  când versiunea publicată include o traducere. Engleza rămâne varianta
  implicită.

### Reparat
- [macOS] Site-urile nu mai rămân blocate în primele minute după conectare sau
  după schimbarea serverului. Tunelul nu transportă IPv6 decât dacă îl
  activați, însă Mac-ul păstra o adresă IPv6 globală funcțională: încerca deci
  IPv6 mai întâi pentru fiecare site dual-stack, iar numai firewallul îl
  oprea, târziu și în mod nesigur. IPv6 este acum declarat inaccesibil cât timp
  tunelul nu îl transportă, iar aceste site-uri trec direct pe IPv4.
- Notele de versiune ale unei actualizări sunt afișate formatat. Titlurile,
  listele și accentuările apăreau ca Markdown brut, iar o intrare împărțită pe
  mai multe linii era ruptă în mai multe puncte.

## [1.0.0] - 2026-08-05
Prima versiune beta publică. Gratuită pe durata beta deschise.
### Adăugat
- Tot traficul trece printr-un transport QUIC care nu poate fi deosebit de HTTP/3, cu un transport
  de rezervă TLS peste TCP pus în concurență cu UDP, ca tunelul să pornească și acolo unde UDP este
  blocat.
- Identificare cu fraza de recuperare a unui portofel în loc de un cont: fără e-mail, fără parolă,
  nimic de divulgat. Fraza nu părăsește niciodată dispozitivul, iar fiecare cerere către API este
  semnată.
- Kill switch care blochează traficul ori de câte ori tunelul nu este activ, pe toate platformele.
- Blocarea reclamelor, a trackerelor, a conținutului pentru adulți, a jocurilor de noroc, a
  programelor malware și a rețelelor sociale pe categorii, rezolvate pe ieșire fără jurnal al
  interogărilor.
- Rutare prin două salturi cu un releu orb (stabilire sigilată HPKE), sigilată post-cuantic
  (X-Wing / ML-KEM-768) când ieșirea publică o cheie.
- Modelarea traficului DAITA și port forwarding NAT-PMP.
- Split tunneling: aplicațiile alese sunt excluse din VPN pe desktop și Android.
- Tunelul apare în indicatorii de rețea GNOME și KDE pe Linux, iar pachetele sysvinit și NixOS sunt
  livrate alături de cele .deb, .rpm și .pacman.
- Adaptare la ultimii kilometri ostili: coadă FQ-CoDel, buffere dimensionate după BDP, ajustarea
  MSS TCP la bugetul real al căii și un indicator MTU redusă când calea măsoară mai puțin decât
  dimensiunea implicită a pachetului.

### Reparat
#### Windows
- Driverul de split tunneling se încarcă sigur la pornire: așteaptă până la două minute în loc de
  opt secunde și repune un driver blocat într-o pornire în așteptare.

### Securitate
#### Linux
- Închide o breșă în regulile de firewall pentru DNS personalizat: doar pachetele fluxurilor
  stabilite sunt acceptate înapoi de la resolverele din rețeaua locală.
