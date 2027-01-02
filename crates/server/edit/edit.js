// The framing page of "Edit in …" (crates/server/src/editors.rs): asks Fileflop which editor opens the file,
// loads that editor in a frame with `?host=parent`, hands it the file when it says it is ready, and takes
// every file it saves to the server. Messages are taken only from that frame's own window, on Fileflop's own
// address, and sent only there. Everything from the address or the server goes on the page as text.
'use strict';

(function () {
  const $ = (id) => document.getElementById(id);
  const params = new URLSearchParams(location.search);
  const me = 'edit-' + Math.random().toString(36).slice(2, 10);
  const ORIGIN = location.origin;

  /** What is open: the place, the folder, the file's name and the stamp of the version the editor has. */
  let current = null;
  /** What the server said about the file (`GET /api/edit`). */
  let info = null;
  /** Saving over the file is allowed (else copies go to the home, or nothing can be saved). */
  let maySave = false;
  /** Opened to look at (`&view=1`, the eye in Fileflop): nothing is saved until the person chooses to edit. */
  let viewing = params.get('view') === '1';
  let editorDirty = false;
  let saving = 0;
  let failed = false;
  let opened = false;
  /** A save waits for the person to choose (a dialog is open). */
  let asking = false;
  /** Something was saved since the page opened. */
  let savedOnce = false;
  let queue = Promise.resolve();
  let toastTimer = 0;
  let lastState = '';
  /** The page is going on to another address by itself: nothing to ask about. */
  let leaving = false;
  /** The free pieces of the editor's title row, in the frame's pixels, the one to use first in front. */
  let gaps = [];
  let measuring = false;
  let measureTimer = 0;
  let measureAgain = false;
  /** A message the person must know is in the state's words: they are never left out for room. */
  let urgent = false;
  /** PdfCraft with more than one file: its tabs fill the title row. The name of the file in front. */
  let manyPdf = false;
  let pdfFront = '';
  /** The names of the PDFs picked or dropped into the editor. */
  const picked = new Set();
  /** GridCraft has a cell being typed: it isn't in the file, and GridCraft doesn't call that a change yet. */
  let cellOpen = false;
  /** Where the logo's question "Save" goes on to once the file is saved (''; not asked). */
  let goingTo = '';
  /** The file, being read while the editor starts (null: not, or used). */
  let ahead = null;
  // No copy could be made: the editor is handed the file as it is.
  let asIs = false;
  // What the server says about the copy it sent (a picture that isn't in it).
  let copyNote = '';

  // ───────── a new file, not saved yet ─────────
  // `/edit?new=docx&root=&dir=` (a click on "New"): the server makes a draft, and the address names it from
  // then on. The work is kept in the draft while the person goes on; their Save asks for a name and a place,
  // and from then on this is the page of that file.

  /** The draft, as the server tells it (`GET /api/draft/info`); null: a file is open. */
  let draft = null;
  /** Something was kept in the draft, or the editor said there is something new. */
  let changed = false;
  /** How often something may have changed (input in the editor, its "dirty"), and how far of that the server
   *  has answered for. Only that counts as kept. */
  let edits = 0;
  let keptEdits = 0;
  let lastInput = 0;
  let cellTimer = 0;
  /** Bytes the editor handed over to be kept that the server hasn't answered for yet. */
  let storing = 0;
  /** When the editor last handed over a file. */
  let answered = 0;
  /** How far `edits` was when the editor was last asked to save. */
  let askedAt = 0;
  /** The box that asks a new file's name is up: closing then always asks. */
  let naming = false;
  let pressed = false;
  /** A save asked of the editor to keep the work, until it arrives (null: none). */
  let expected = null;
  /** The person's Save came while a keeping was under way: done when that one has arrived. */
  let wanted = false;
  /** A keeping is under way. */
  let keeping = false;
  /** The bytes last kept, to keep nothing twice. */
  let kept = null;
  /** PdfCraft: what it handed over and Fileflop hasn't got (a save that failed or was refused, another PDF than
   *  the one being kept). PdfCraft calls such a PDF clean, so only this remembers it. An entry goes when a later
   *  save that holds all of it is written: that is the same document, whatever its name is. */
  let unsent = [];
  /** The copies made beside the file of a PDF that couldn't be taken for it: a later save that holds all of
   *  one goes into that one. */
  const copies = [];
  /** PdfCraft says nothing of which document it hands over: one that doesn't hold all the page has may be the
   *  same one written anew (pages deleted or moved) or another of the same name. The person is asked each time.
   *  `chosen`: the bytes they last said belong in the file; what holds all of them is not asked about again
   *  because a PDF of the same name was picked. */
  let chosen = null;
  /** They didn't want a new file's kept copy written with such a document: not asked again by itself. */
  let noKeep = false;
  /** The name each entry of `unsent` was handed over under. */
  const handedAs = new WeakMap();
  /** The names PdfCraft gives documents it makes itself. */
  const MADE = /^(untitled|combined|scan|clipboard|document|dropped|images|pictures|compare report)( ?\(?\d+\)?)?$/;
  /** Why the work couldn't be kept, or ''; the bytes that couldn't, and when they are sent again. */
  let notKept = '';
  let held = null;

  /** Said when a file was saved and another tab's newer work is still there. */
  const NEWER = 'Newer changes from another tab stay under Unsaved.';

  /** No other document in the editor can have the opened one's name: not one the editor makes up, and none
   *  made from a file of a name it starts with (`a_signed.pdf` from `a.pdf`). */
  function sole() {
    const stem = (n) => String(n).replace(/\.[^.]*$/, '').toLowerCase();
    const own = stem(current.handed || current.name);
    return !MADE.test(own) && ![...picked].some((n) => own.startsWith(stem(n)));
  }

  /** The words of a new file, in the person's language. */
  const WORDS = {
    'Untitled': ['Naamloos', 'Unbenannt', 'Sans titre', 'Sin título'],
    'Not saved yet': ['Nog niet opgeslagen', 'Noch nicht gespeichert', 'Pas encore enregistré', 'Aún sin guardar'],
    'Kept as unsaved': ['Bewaard als niet opgeslagen', 'Als ungespeichert aufbewahrt', 'Conservé comme non enregistré', 'Conservado como sin guardar'],
    'Not kept': ['Niet bewaard', 'Nicht aufbewahrt', 'Non conservé', 'No conservado'],
    'Saving': ['Opslaan', 'Speichern', 'Enregistrement', 'Guardando'],
    'Saved': ['Opgeslagen', 'Gespeichert', 'Enregistré', 'Guardado'],
    'Opening': ['Openen', 'Öffnen', 'Ouverture', 'Abriendo'],
    'Save': ['Opslaan', 'Speichern', 'Enregistrer', 'Guardar'],
    'Save as a file': ['Opslaan als bestand', 'Als Datei speichern', 'Enregistrer comme fichier', 'Guardar como archivo'],
    'Name': ['Naam', 'Name', 'Nom', 'Nombre'],
    'Where': ['Waar', 'Wo', 'Emplacement', 'Dónde'],
    'Up one folder': ['Een map omhoog', 'Eine Ebene höher', 'Dossier parent', 'Subir una carpeta'],
    'No folders here': ['Geen mappen hier', 'Keine Ordner hier', 'Aucun dossier ici', 'No hay carpetas aquí'],
    'Cancel': ['Annuleren', 'Abbrechen', 'Annuler', 'Cancelar'],
    'The folder you started in can\'t take it any more.': ['In de map waar je begon kan het niet meer.', 'Im Ordner, in dem du begonnen hast, geht es nicht mehr.', 'Le dossier de départ ne peut plus le recevoir.', 'La carpeta en la que empezaste ya no lo admite.'],
    'Fileflop couldn\'t be reached. Check the connection and try again.': ['Fileflop is niet bereikbaar. Controleer de verbinding en probeer het opnieuw.', 'Fileflop ist nicht erreichbar. Prüfe die Verbindung und versuche es erneut.', 'Impossible de joindre Fileflop. Vérifiez la connexion et réessayez.', 'No se puede conectar con Fileflop. Comprueba la conexión e inténtalo de nuevo.'],
    'Your work is only in this tab: keep it open until you have saved it.': ['Je werk staat alleen in dit tabblad: houd het open tot je het hebt opgeslagen.', 'Deine Arbeit ist nur in diesem Tab: Lass ihn offen, bis du sie gespeichert hast.', 'Votre travail n’est que dans cet onglet : gardez-le ouvert jusqu’à l’enregistrement.', 'Tu trabajo solo está en esta pestaña: déjala abierta hasta que lo guardes.'],
    'This unsaved file isn\'t there any more.': ['Dit niet-opgeslagen bestand is er niet meer.', 'Diese ungespeicherte Datei gibt es nicht mehr.', 'Ce fichier non enregistré n’existe plus.', 'Este archivo sin guardar ya no existe.'],
    'Back to Fileflop': ['Terug naar Fileflop', 'Zurück zu Fileflop', 'Retour à Fileflop', 'Volver a Fileflop'],
    'This file can\'t be opened here': ['Dit bestand kan hier niet worden geopend', 'Diese Datei kann hier nicht geöffnet werden', 'Ce fichier ne peut pas être ouvert ici', 'Este archivo no se puede abrir aquí'],
    'Downloaded': ['Gedownload', 'Heruntergeladen', 'Téléchargé', 'Descargado'],
    'My files': ['Mijn bestanden', 'Meine Dateien', 'Mes fichiers', 'Mis archivos'],
    'Not everything is saved': ['Niet alles is opgeslagen', 'Nicht alles ist gespeichert', 'Tout n’est pas enregistré', 'No todo está guardado'],
    'A PDF open here still has changes that aren\'t saved. Bring it to the front and save it.': ['Een hier geopende PDF heeft nog niet-opgeslagen wijzigingen. Haal die naar voren en sla hem op.', 'Ein hier geöffnetes PDF hat noch ungespeicherte Änderungen. Hol es nach vorn und speichere es.', 'Un PDF ouvert ici a encore des modifications non enregistrées. Affichez-le et enregistrez-le.', 'Un PDF abierto aquí aún tiene cambios sin guardar. Tráelo al frente y guárdalo.'],
    'Is this the same PDF?': ['Is dit dezelfde PDF?', 'Ist das dieselbe PDF?', 'Est-ce le même PDF ?', '¿Es el mismo PDF?'],
    'This may not be the PDF as it was opened here: pages may have been deleted or moved, or it may be another PDF of the same name. Save it into "{name}", or beside it?': ['Dit is misschien niet de PDF zoals die hier is geopend: er kunnen pagina’s zijn verwijderd of verplaatst, of het is een andere PDF met dezelfde naam. Opslaan in "{name}", of ernaast?', 'Das ist vielleicht nicht die PDF, wie sie hier geöffnet wurde: Seiten wurden vielleicht gelöscht oder verschoben, oder es ist eine andere PDF mit demselben Namen. In "{name}" speichern oder daneben?', 'Ce n’est peut-être pas le PDF tel qu’il a été ouvert ici : des pages ont pu être supprimées ou déplacées, ou c’est un autre PDF du même nom. L’enregistrer dans « {name} » ou à côté ?', 'Puede que este no sea el PDF tal como se abrió aquí: quizá se borraron o movieron páginas, o es otro PDF con el mismo nombre. ¿Guardarlo en «{name}» o al lado?'],
    'Save into the file': ['Opslaan in het bestand', 'In der Datei speichern', 'Enregistrer dans le fichier', 'Guardar en el archivo'],
    'Save beside': ['Ernaast opslaan', 'Daneben speichern', 'Enregistrer à côté', 'Guardar al lado'],
    'Don\'t save': ['Niet opslaan', 'Nicht speichern', 'Ne pas enregistrer', 'No guardar'],
    'This may not be the PDF you began with: pages may have been deleted or moved, or it may be another PDF. Keep it as this new file?': ['Dit is misschien niet de PDF waarmee je begon: er kunnen pagina’s zijn verwijderd of verplaatst, of het is een andere PDF. Als dit nieuwe bestand bewaren?', 'Das ist vielleicht nicht die PDF, mit der du begonnen hast: Seiten wurden vielleicht gelöscht oder verschoben, oder es ist eine andere PDF. Als diese neue Datei aufbewahren?', 'Ce n’est peut-être pas le PDF de départ : des pages ont pu être supprimées ou déplacées, ou c’est un autre PDF. Le conserver comme ce nouveau fichier ?', 'Puede que este no sea el PDF con el que empezaste: quizá se borraron o movieron páginas, o es otro PDF. ¿Conservarlo como este archivo nuevo?'],
    'Keep it': ['Bewaren', 'Aufbewahren', 'Conserver', 'Conservar'],
    'Don\'t keep it': ['Niet bewaren', 'Nicht aufbewahren', 'Ne pas conserver', 'No conservar'],
    'This other PDF isn\'t kept by itself. Save it to keep it.': ['Deze andere PDF wordt niet vanzelf bewaard. Sla hem op om hem te houden.', 'Dieses andere PDF wird nicht von selbst aufbewahrt. Speichere es, um es zu behalten.', 'Cet autre PDF n’est pas conservé tout seul. Enregistrez-le pour le garder.', 'Este otro PDF no se conserva solo. Guárdalo para conservarlo.'],
    'Not kept yet': ['Nog niet bewaard', 'Noch nicht aufbewahrt', 'Pas encore conservé', 'Aún no conservado'],
    "A new file can't be saved straight into a connected folder. Save it here, then move it.": ["Een nieuw bestand kan niet rechtstreeks in een verbonden map worden opgeslagen. Sla het hier op en verplaats het daarna.", "Eine neue Datei kann nicht direkt in einem verbundenen Ordner gespeichert werden. Speichere sie hier und verschiebe sie dann.", "Un nouveau fichier ne peut pas être enregistré directement dans un dossier connecté. Enregistrez-le ici, puis déplacez-le.", "Un archivo nuevo no se puede guardar directamente en una carpeta conectada. Guárdalo aquí y muévelo después."],
    'Not kept yet: finish the text box': ["Nog niet bewaard: maak het tekstvak af", "Noch nicht aufbewahrt: Textfeld abschließen", "Pas encore conservé : terminez la zone de texte", "Aún no conservado: termina el cuadro de texto"],
    'Newer changes from another tab stay under Unsaved.': ["Nieuwere wijzigingen uit een ander tabblad blijven onder Niet opgeslagen staan.", "Neuere Änderungen aus einem anderen Tab bleiben unter Ungespeichert.", "Les modifications plus récentes d’un autre onglet restent sous Non enregistrés.", "Los cambios más recientes de otra pestaña siguen en Sin guardar."],
    'Changed in another tab': ['Gewijzigd in een ander tabblad', 'In einem anderen Tab geändert', 'Modifié dans un autre onglet', 'Cambiado en otra pestaña'],
    'This unsaved file was changed in another tab or window.': ['Dit niet-opgeslagen bestand is in een ander tabblad of venster gewijzigd.', 'Diese ungespeicherte Datei wurde in einem anderen Tab oder Fenster geändert.', 'Ce fichier non enregistré a été modifié dans un autre onglet ou une autre fenêtre.', 'Este archivo sin guardar se cambió en otra pestaña o ventana.'],
    'Keep both': ['Beide houden', 'Beide behalten', 'Garder les deux', 'Conservar los dos'],
    'Replace with mine': ['Vervangen door het mijne', 'Durch meine ersetzen', 'Remplacer par le mien', 'Sustituir por el mío'],
    'Kept again as a new unsaved file.': ['Opnieuw bewaard als een nieuw niet-opgeslagen bestand.', 'Erneut als neue ungespeicherte Datei aufbewahrt.', 'Conservé à nouveau comme un nouveau fichier non enregistré.', 'Conservado de nuevo como un archivo sin guardar nuevo.'],
    'You were signed out. Keep this tab open, sign in to Fileflop in another tab, then save.': ['Je bent afgemeld. Houd dit tabblad open, meld je in een ander tabblad aan bij Fileflop en sla dan op.', 'Du wurdest abgemeldet. Lass diesen Tab offen, melde dich in einem anderen Tab bei Fileflop an und speichere dann.', 'Vous avez été déconnecté. Gardez cet onglet ouvert, connectez-vous à Fileflop dans un autre onglet, puis enregistrez.', 'Se ha cerrado tu sesión. Deja abierta esta pestaña, inicia sesión en Fileflop en otra y guarda.'],
    'Save as…': ['Opslaan als…', 'Speichern unter…', 'Enregistrer sous…', 'Guardar como…'],
    'Edit': ['Bewerken', 'Bearbeiten', 'Modifier', 'Editar'],
    'No changes': ['Geen wijzigingen', 'Keine Änderungen', 'Aucune modification', 'Sin cambios'],
    'Not saved': ['Niet opgeslagen', 'Nicht gespeichert', 'Non enregistré', 'Sin guardar'],
    'Viewing': ['Bekijken', 'Ansicht', 'Lecture', 'Viendo'],
    'Can view': ['Alleen bekijken', 'Nur ansehen', 'Lecture seule', 'Solo lectura'],
    'More': ['Meer', 'Mehr', 'Plus', 'Más'],
    'Show in folder': ['In map tonen', 'Im Ordner zeigen', 'Afficher dans le dossier', 'Mostrar en la carpeta'],
    'Leave without saving?': ['Weggaan zonder op te slaan?', 'Ohne Speichern verlassen?', 'Quitter sans enregistrer ?', '¿Salir sin guardar?'],
    'Your changes aren\'t saved yet.': ['Je wijzigingen zijn nog niet opgeslagen.', 'Deine Änderungen sind noch nicht gespeichert.', 'Vos modifications ne sont pas encore enregistrées.', 'Tus cambios aún no están guardados.'],
    'Stay': ['Blijven', 'Bleiben', 'Rester', 'Quedarse'],
    'Leave without saving': ['Weggaan zonder op te slaan', 'Ohne Speichern verlassen', 'Quitter sans enregistrer', 'Salir sin guardar'],
  };
  function say(text) {
    const at = ['nl', 'de', 'fr', 'es'].indexOf((draft || info || {}).lang);
    return at >= 0 && WORDS[text] ? WORDS[text][at] : text;
  }

  async function draftCall(what, query, body, extra) {
    let r;
    try {
      r = await fetch('/api/draft/' + what + '?' + new URLSearchParams(query), Object.assign({
        method: body === undefined ? 'GET' : 'POST',
        credentials: 'same-origin',
        cache: 'no-store',
        headers: { 'X-Fileflop': me, 'Content-Type': 'application/octet-stream' },
        body,
      }, extra));
    } catch (_) {
      throw new Error(say('Fileflop couldn\'t be reached. Check the connection and try again.'));
    }
    if (r.ok) return r;
    let text = r.status === 404 ? say('This unsaved file isn\'t there any more.') : await problemText(r);
    try { text = JSON.parse(text).text || text; } catch (_) { /* (plain words already) */ }
    const room = /^That doesn't fit\. Your files may hold (.+), and (.+) is left\.$/.exec(text);
    const at = draft ? ['nl', 'de', 'fr', 'es'].indexOf(draft.lang) : -1;
    if (room && at >= 0) {
      text = ['Dat past niet. Je bestanden mogen $1 bevatten en er is nog $2 vrij.', 'Das passt nicht. Deine Dateien dürfen $1 belegen, und $2 sind frei.', 'Cela ne rentre pas. Vos fichiers peuvent occuper $1 et il reste $2.', 'No cabe. Tus archivos pueden ocupar $1 y quedan $2.'][at].replace('$1', room[1]).replace('$2', room[2]);
    }
    const e = new Error(text);
    e.status = r.status;
    e.signIn = r.status === 401;
    if (e.signIn) e.message = say('You were signed out. Keep this tab open, sign in to Fileflop in another tab, then save.');
    throw e;
  }

  /** The draft the address names, made first for `?new=`. */
  async function openDraft() {
    const make = async () => {
      const q = { ext: params.get('new'), root: params.get('root') || '', dir: params.get('dir') || '/' };
      const d = await (await draftCall('new', q, '')).json();
      history.replaceState(null, '', '/edit?' + new URLSearchParams({ draft: d.id, new: q.ext, root: q.root, dir: q.dir }));
      return d.id;
    };
    let id = params.get('draft') || await make();
    let where;
    try {
      where = await (await draftCall('info', { id })).json();
    } catch (e) {
      // (An untouched one is thrown away when its tab closes, a reload among them: it starts again.)
      if (e.status !== 404 || !params.get('new') || !params.get('draft')) throw e;
      id = await make();
      where = await (await draftCall('info', { id })).json();
    }
    return where;
  }

  /** Asks the editor to save, as its own Save does; false: it can't be asked now. */
  async function askSave() {
    const w = frame().contentWindow;
    if (!w) return false;
    try {
      const app = w[info.prefix];
      if (info.prefix !== 'pdfcraft' && app && typeof app.execute === 'function') {
        askedAt = edits;
        Promise.resolve(app.execute('file.save', {})).catch(() => {});
        return true;
      }
      // (PdfCraft has no call for it: the keys of Save, given to the program itself.)
      const canvas = w.document.querySelector('canvas');
      if (!canvas) return false;
      askedAt = edits;
      // (It hears keys only when its canvas has them: a click on the bar takes them. Not from a text box,
      // which has them already. The bar's own control gets them back afterwards.)
      if (!typing(w)) {
        const had = document.activeElement;
        canvas.focus();
        if (had && had !== document.body && had !== frame()) setTimeout(() => { if (!asking) had.focus(); }, 300);
      }
      for (const kind of ['keydown', 'keyup']) canvas.dispatchEvent(new w.KeyboardEvent(kind, { key: 's', code: 'KeyS', ctrlKey: true, bubbles: true, cancelable: true }));
      return true;
    } catch (_) {
      return false;
    }
  }

  /** PdfCraft says nothing when asked to save a file without changes. It says "changed" only a moment after
   *  a change, so its flag alone proves nothing: clean is when, besides, the server has answered for all the
   *  person did. Then what the draft holds is what the editor has. */
  function cleanPdf() {
    return !!draft && info.prefix === 'pdfcraft' && !otherInFront() && edits === keptEdits && !editorDirty && !storing && !notKept && !unsent.length && !typing(frame().contentWindow);
  }

  /** The person's Save (their keys, or the button). */
  function personSaves() {
    // (Bytes that couldn't be stored are still what a PdfCraft has that nothing was done in since.)
    const unstored = held && info.prefix === 'pdfcraft' && !otherInFront() && held.at === edits && !editorDirty && !unsent.length && !typing(frame().contentWindow) ? held : null;
    if (expected || storing) wanted = true;
    else if (unstored) saveStored(unstored.bytes, unstored.at);
    else if (cleanPdf()) saveStored(null, keptEdits);
    else {
      const asked = Date.now();
      const at = edits;
      askSave();
      // (Nothing to save: after its silence, what is stored is what it has.)
      if (draft && info.prefix === 'pdfcraft' && !otherInFront()) {
        setTimeout(() => {
          if (draft && answered < asked && edits === at && !editorDirty && !storing && !expected && !asking && saving === 0) saveStored(held && held.bytes, at);
        }, 2500);
      }
    }
  }

  /** Name and place for the draft's own bytes (or those that couldn't be stored), which are as of `at`. */
  function saveStored(bytes, at) {
    queue = queue.then(async () => saveDraft({}, bytes || new Uint8Array((await readFile()).bytes), current.name, at)).catch(() => {
      failed = true;
      setState();
    });
  }

  function unkept() {
    return !!draft && (!!notKept || (changed && edits > keptEdits));
  }

  const fromBase64 = (text) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

  /** The work as it is now, asked of the editor, when that can be done without ending what is being typed.
   *  GridCraft and DeckCraft hand over their bytes without a Save; the others are asked to save. */
  async function keepNow() {
    if (!unkept() || keeping || storing || expected || held || asking || saving > 0 || otherInFront()) return;
    const w = frame().contentWindow;
    const app = w && w[info.prefix];
    if (!app && info.prefix !== 'pdfcraft') return;
    keeping = true;
    try {
      if (info.prefix === 'gridcraft' || info.prefix === 'deckcraft') {
        const before = edits;
        const seen = await app.uiInspect({});
        // (A key that came meanwhile may have begun a cell.)
        if (edits !== before) return;
        // (Asking for the bytes ends what is being typed in a cell or a text box: not then.)
        if (info.prefix === 'gridcraft' && (seen.mode !== 'Ready' || seen.editor)) return;
        // (DeckCraft's Save leaves the text being typed open, and what it hands over has that text.)
        if (info.prefix === 'deckcraft' && typing(w)) {
          expected = { at: edits, since: Date.now() };
          if (!await askSave()) expected = null;
          return;
        }
        const at = edits;
        const r = await app.execute('file.saveBytes', info.prefix === 'deckcraft' ? { format: 'pptx' } : {});
        const text = r && (r.base64 || r.data);
        if (typeof text === 'string') await keep(fromBase64(text), at);
        return;
      }
      // (PdfCraft's Save closes the text box being typed in.)
      if (info.prefix === 'pdfcraft' && typing(w)) return;
      expected = { at: edits, since: Date.now() };
      if (!await askSave()) expected = null;
    } catch (_) {
      /* (asked again at the next pause) */
    } finally {
      keeping = false;
      setState();
    }
  }

  /** A text field of the editor has the keys. */
  function typing(w) {
    const at = w.document.activeElement;
    return !!at && (at.tagName === 'INPUT' || at.tagName === 'TEXTAREA');
  }

  const same = (a, b) => !!a && !!b && a.length === b.length && a.every((x, i) => x === b[i]);

  /** PdfCraft adds to the bytes a document had and never rewrites them when it saves, so all of `a` at the
   *  start of `b` means that `b` holds everything `a` held. A PDF that was picked, dropped or made inside the
   *  editor doesn't start like the opened one, whatever it is called. */
  function holds(b, a) {
    if (!a || !b || b.length < a.length) return false;
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
  }

  /** `bytes` are in Fileflop now. */
  function arrivedAll(bytes) {
    unsent = unsent.filter((had) => !holds(bytes, had));
  }

  /** The bytes of the file, or of the new file's kept copy, as the page last had them. */
  function latest() {
    return draft && held ? held.bytes : kept;
  }

  /** Another draft for the work on the screen: the one it was in is gone, or is another tab's now. */
  async function anew() {
    const q = { ext: draft.ext, root: draft.root, dir: draft.dir };
    const made = await (await draftCall('new', q, '')).json();
    draft.id = made.id;
    draft.stamp = made.stamp;
    history.replaceState(null, '', '/edit?' + new URLSearchParams({ draft: made.id, new: q.ext, root: q.root, dir: q.dir }));
  }

  /** The work as the editor had it at `at` (edits), into the draft. */
  async function keep(bytes, at) {
    if (!draft) return;
    try {
      if (changed && !same(kept, bytes)) {
        let answer;
        for (let tries = 0; ; tries++) {
          try {
            answer = await (await draftCall('put', { id: draft.id, stamp: draft.stamp }, new Blob([bytes]))).json();
            break;
          } catch (e) {
            if (tries > 1) throw e;
            if (e.status === 409) {
              const pick = await ask(say('Changed in another tab'), say('This unsaved file was changed in another tab or window.'), [
                { key: 'mine', text: say('Replace with mine') },
                { key: 'cancel', text: say('Keep both'), main: true },
              ]);
              if (pick === 'mine') draft.stamp = '';
              else await anew();
            } else if (e.status === 404 || e.status === 410) {
              await anew();
              toast(say('Kept again as a new unsaved file.'));
            } else {
              throw e;
            }
          }
        }
        draft.stamp = answer.stamp;
        kept = bytes.slice();
      }
      keptEdits = Math.max(keptEdits, at);
      notKept = '';
      held = null;
      arrivedAll(bytes);
    } catch (e) {
      // (Sent again later, and later each time: not asked of the editor again.)
      const wait = Math.min(held ? held.wait * 2 : 10000, 300000);
      held = { bytes, at, wait, when: Date.now() + wait };
      notKept = e.message;
    }
    showNote();
    setState();
  }

  /** What the person does inside the editor (on Fileflop's own address): keeping waits for a pause. */
  function watch(w) {
    const note = (e) => {
      if (!e.isTrusted) return;
      lastInput = Date.now();
      const saveKeys = e.type === 'keydown' && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's';
      const alone = e.type === 'keydown' && ['Control', 'Meta', 'Shift', 'Alt'].includes(e.key);
      if (e.type !== 'keyup' && e.type !== 'pointerdown' && !saveKeys && !alone) edits++;
      if (saveKeys) askedAt = edits;
      if (e.type === 'pointerdown') pressed = true;
      if (e.type === 'pointerup' || e.type === 'pointercancel') pressed = false;
      // (A cell ended and no key followed at once: kept now, so that it is kept while the next one is typed.)
      if (e.type === 'keydown') clearTimeout(cellTimer);
      if (e.type === 'keyup' && (e.key === 'Enter' || e.key === 'Tab') && draft && info.prefix === 'gridcraft') cellTimer = setTimeout(keepNow, 300);
      if (e.type === 'keydown' && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's' && draft) {
        // (While a keeping is under way its answer would be taken for theirs: theirs is asked after it.
        // Before the editor's program had the keys, as right after it opened, it is asked of it here too, not
        // left to the browser's "Save page".)
        if (info.prefix === 'pdfcraft' || expected || storing || !/^(CANVAS|INPUT|TEXTAREA)$/.test((e.target && e.target.tagName) || '')) {
          e.preventDefault();
          e.stopImmediatePropagation();
          if (!asking && !e.repeat) personSaves();
        }
      }
    };
    for (const kind of ['keydown', 'keyup', 'pointerdown', 'pointerup', 'pointercancel', 'input', 'paste', 'drop']) w.addEventListener(kind, note, true);
  }

  /** The keeping asked of the editor arrived, or never will: a Save that waited for it is asked now. */
  function arrived() {
    expected = null;
    if (wanted && !storing) {
      wanted = false;
      personSaves();
    }
  }

  function keeper() {
    // (PdfCraft says nothing when there is nothing to save, as after clicks that changed nothing. It was
    // asked with its keys, and by now would have said that something changed.)
    if (expected && info.prefix === 'pdfcraft' && !document.hidden && Date.now() - expected.since > 2500 && answered < expected.since
      && !otherInFront() && edits === expected.at && !editorDirty && !notKept && !storing && !asking && !typing(frame().contentWindow)) {
      keptEdits = expected.at;
      arrived();
    }
    // (One that never came: the editor didn't take the asking. A hidden tab answers when it is shown.)
    if (expected && !document.hidden && Date.now() - expected.since > 15000) arrived();
    if (held) {
      if (Date.now() >= held.when && !keeping && !asking && saving === 0) {
        keeping = true;
        keep(held.bytes, held.at).finally(() => { keeping = false; });
      }
    } else if (!pressed && Date.now() - lastInput > 2000) {
      keepNow();
    }
    setState();
  }

  /** Name and place. Resolves with the file it became, or null (cancelled). */
  async function nameAndPlace(bytes) {
    let now;
    try {
      now = await (await draftCall('info', { id: draft.id })).json();
    } catch (_) {
      now = draft;
    }
    const box = $('save-as');
    const name = $('save-name');
    const place = $('save-place');
    const list = $('save-folders');
    const error = $('save-error');
    let dir = now.dir;
    $('save-title').textContent = say('Save as a file');
    $('save-name-label').textContent = say('Name');
    $('save-place-label').textContent = say('Where');
    $('save-up').textContent = say('Up one folder');
    $('save-cancel').textContent = say('Cancel');
    $('save-ok').textContent = say('Save');
    $('save-moved').textContent = say('The folder you started in can\'t take it any more.');
    $('save-moved').hidden = !now.moved;
    $('save-remote').textContent = say("A new file can't be saved straight into a connected folder. Save it here, then move it.");
    $('save-remote').hidden = !now.remote;
    error.textContent = '';
    name.value = say('Untitled') + '.' + draft.ext;
    place.replaceChildren(...now.places.map((p) => {
      const o = el('option', say(p.name));
      o.value = p.id;
      return o;
    }));
    place.value = now.root;

    let listed = 0;
    async function show() {
      const turn = ++listed;
      $('save-dir').textContent = dir;
      $('save-up').disabled = dir === '/';
      list.replaceChildren();
      let folders = [];
      try {
        const r = await fetch('/api/list?' + new URLSearchParams({ root: place.value, path: dir }), { credentials: 'same-origin', cache: 'no-store' });
        if (!r.ok) throw new Error(await problemText(r));
        folders = (await r.json()).filter((e) => e.is_dir);
      } catch (e) {
        if (turn === listed) error.textContent = e.message;
        return;
      }
      if (turn !== listed) return;
      for (const f of folders) {
        const b = button(f.name, false, () => { dir = f.path; error.textContent = ''; show(); });
        list.append(b);
      }
      if (!folders.length) list.append(el('p', say('No folders here')));
    }

    return new Promise((resolve) => {
      let busy = false;
      let gone = false;
      const done = (saved) => {
        box.hidden = true;
        box.onkeydown = null;
        naming = false;
        asking = false;
        setState();
        frame().focus();
        resolve(saved);
      };
      const go = async () => {
        if (busy) return;
        busy = true;
        saving++;
        setState();
        error.textContent = '';
        try {
          // (A keeping on its way changes the draft's stamp: waited for, or it would be taken for another tab's.)
          const send = async () => {
            while (keeping) await new Promise((on) => setTimeout(on, 100));
            return draftCall('save', { id: draft.id, stamp: draft.stamp, root: place.value, dir, name: name.value, body: '1' }, new Blob([bytes]));
          };
          let r;
          try {
            if (gone) await anew();
            gone = false;
            r = await send();
          } catch (e) {
            // (Thrown away meanwhile: the work is here, so it is saved all the same. Saved from another tab:
            // that is said, and Save again makes a file of this one too.)
            if (e.status === 410) gone = true;
            if (e.status !== 404) throw e;
            await anew();
            r = await send();
          }
          const saved = await r.json();
          saved.place = place.options[place.selectedIndex].text;
          done(saved);
        } catch (e) {
          let text = e.message;
          try { text = JSON.parse(text).text; } catch (_) { /* (plain words already) */ }
          error.textContent = text;
          name.focus();
        } finally {
          busy = false;
          saving--;
          setState();
        }
      };
      place.onchange = () => { dir = '/'; error.textContent = ''; show(); };
      $('save-up').onclick = () => { dir = dirOf(dir); error.textContent = ''; show(); };
      $('save-cancel').onclick = () => done(null);
      $('save-ok').onclick = go;
      box.onkeydown = (e) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          done(null);
        } else if (e.key === 'Enter' && e.target === name) {
          e.preventDefault();
          // (A held key doesn't answer.)
          if (!e.repeat && !e.isComposing) go();
        }
      };
      asking = true;
      naming = true;
      setState();
      box.hidden = false;
      name.focus();
      name.setSelectionRange(0, name.value.length - draft.ext.length - 1);
      show();
    });
  }

  /** The person's own Save of a draft: asks where, and from then on the page is that file's. */
  async function saveDraft(m, bytes, given, asOf) {
    if (m.export === true) {
      // (No file yet to put it beside.)
      download(given === current.handed ? current.name : given.replace(/^Untitled/, say('Untitled')), bytes);
      toEditor({ type: info.prefix + ':saved', name: given });
      toast(say('Downloaded'));
      return;
    }
    changed = true;
    const saved = await nameAndPlace(bytes);
    if (!saved) {
      goingTo = '';
      changed = true;
      await keep(bytes, asOf);
      return;
    }
    if (goingTo) {
      // (The logo's "Save": named, saved, and back to where it leads, with the file selected there.)
      const dir = dirOf(saved.path).split('/').filter(Boolean).map((s) => '/' + encodeURIComponent(s)).join('');
      goingTo = '/#/files/' + encodeURIComponent(saved.root) + dir + '?select=' + encodeURIComponent(saved.name);
      arrivedAll(bytes);
      if (!manyPdf && !unsent.length) {
        held = null;
        notKept = '';
        current = { root: saved.root, path: saved.path, dir: dirOf(saved.path), name: saved.name };
        return goOn();
      }
    }
    const was = draft;
    held = null;
    wanted = false;
    current = { root: saved.root, path: saved.path, dir: dirOf(saved.path), name: saved.name, alias: given, stamp: saved.stamp, place: saved.place };
    draft = null;
    kept = bytes.slice();
    arrivedAll(bytes);
    notKept = '';
    failed = false;
    savedOnce = true;
    maySave = true;
    history.replaceState(null, '', '/edit?' + new URLSearchParams({ root: saved.root, path: saved.path }));
    // (The editor's own title would go on saying "Untitled". WordCraft takes the name (below); the others are opened
    // again on the file, which holds what was on the screen. Not while a PDF may be unsaved: that would drop it.)
    if (info.prefix !== 'wordcraft' && !manyPdf && !unsent.length && !(info.prefix === 'pdfcraft' && editorDirty)) {
      leaving = true;
      location.replace('/edit?' + new URLSearchParams({ root: saved.root, path: saved.path, saved: was.lang || 'en', ...(saved.other ? { other: '1' } : {}) }));
      return;
    }
    try {
      info = await getInfo(saved.root, saved.path);
      maySave = info.may_save;
    } catch (_) {
      info.may_save = true;
    }
    $('save').textContent = say('Save');
    $('save').hidden = true;
    $('note').hidden = true;
    showFile();
    sayOpen(false);
    toEditor({ type: info.prefix + ':saved', name: saved.name });
    nameInEditor(saved.name);
    setState();
    const at = ['nl', 'de', 'fr', 'es'].indexOf(was.lang);
    toast((at >= 0 ? WORDS.Saved[at] : 'Saved') + ' "' + saved.name + '"' + (saved.other ? '. ' + say(NEWER) : ''));
    if (goingTo) await goOn();
  }

  // ───────── showing ─────────

  function el(tag, text, cls) {
    const e = document.createElement(tag);
    if (text !== undefined) e.textContent = text;
    if (cls) e.className = cls;
    return e;
  }

  function setState() {
    if (draft) return draftState();
    let state = 'saved';
    let text = savedOnce ? 'Saved' : 'No changes';
    if (asking) {
      state = 'asking';
      text = 'Not saved';
    } else if (saving > 0) {
      state = 'saving';
      text = 'Saving';
    } else if (failed || unsent.length) {
      state = 'failed';
      text = 'Not saved';
    } else if (viewing && opened) {
      state = 'look';
      text = 'Viewing';
    } else if (editorDirty || cellOpen) {
      state = 'unsaved';
      text = 'Not saved';
    } else if (!opened) {
      state = 'opening';
      text = 'Opening';
    } else if (!maySave && info && !info.copies) {
      state = 'look';
      text = 'Can view';
    }
    // (The editor's own Save is there too; this one is for changes that wait.)
    $('save').hidden = !(opened && !viewing && maySave && (editorDirty || cellOpen || failed || unsent.length) && canAsk());
    putState(state, say(text));
  }

  function draftState() {
    let state = 'unsaved';
    // (PdfCraft's text box is only kept once it is finished: said, so that it isn't waited for.)
    const box = !!info && info.prefix === 'pdfcraft' && opened && !!frame().contentWindow && typing(frame().contentWindow);
    let text = say(!changed ? 'Not saved yet' : !unkept() && !unsent.length ? 'Kept as unsaved' : box ? 'Not kept yet: finish the text box' : 'Not kept yet');
    if (asking) {
      state = 'asking';
      text = say('Not saved yet');
    } else if (saving > 0) {
      state = 'saving';
      text = say('Saving');
    } else if (notKept) {
      state = 'failed';
      text = say('Not kept');
    } else if (!opened) {
      state = 'opening';
      text = say('Opening');
    }
    putState(state, text, box && unkept());
  }

  function putState(state, text, must) {
    urgent = !!must || state === 'failed';
    const key = state + '|' + text + '|' + $('save').hidden;
    if (key === lastState) return;
    lastState = key;
    $('state').dataset.state = state;
    $('state').title = text;
    $('state-text').textContent = text;
    place();
    // (The editor's own row may have changed with it, as its title does.)
    measureSoon(900);
  }

  /** From looking to editing: the same file stays open, and what the place allows is said as for any edit. */
  function stopViewing() {
    if (!viewing) return;
    viewing = false;
    $('edit').hidden = true;
    lastState = '';
    sayOpen(false);
    showNote();
    setState();
  }

  /** The line under the bar: what the place allows (when editing and saving over the file isn't), and what
   *  the server says about a file handed to the editor under another name (macros that aren't kept). */
  function showNote() {
    if (!info) return;
    if (draft) {
      $('note').textContent = notKept ? notKept + ' ' + say('Your work is only in this tab: keep it open until you have saved it.') : '';
      $('note').hidden = !notKept;
      return;
    }
    const lines = [];
    if (!viewing && !maySave) {
      lines.push(info.copies
        ? 'You can look here, but not change this file. Saving keeps a copy in ' + info.copies + '.'
        : 'You can look at this file, but changes can\'t be saved. ' + info.why);
    }
    // (That a copy was made is only said once there is one.)
    if (info.note && current && (opened || !info.made)) lines.push(info.note);
    if (copyNote && opened) lines.push(copyNote);
    $('note').textContent = lines.join(' ');
    $('note').hidden = !lines.length;
  }

  // ───────── who else has it open ─────────

  let toldOpen = false;

  /** Says which file is open here (`last`: none any more), and shows who else edits it. Nobody is kept waiting. */
  async function sayOpen(last) {
    if (!current || !current.path || (last && !toldOpen)) return;
    const here = current;
    const said = last ? {} : { root: here.root, path: here.path, editing: !viewing && maySave };
    toldOpen = !last;
    try {
      const r = await fetch('/api/open', {
        method: 'POST',
        credentials: 'same-origin',
        keepalive: last === true,
        headers: { 'X-Fileflop': me, 'Content-Type': 'application/json' },
        body: JSON.stringify(said),
      });
      if (last || here !== current) return;
      const who = r.ok ? Object.values(await r.json()).flat().filter((p) => p.editing).map((p) => p.name) : [];
      const names = who.length > 1 ? who.slice(0, -1).join(', ') + ' and ' + who[who.length - 1] : who[0];
      $('others').textContent = who.length ? names + (who.length > 1 ? ' are' : ' is') + ' editing this too. Whoever saves last is asked which version to keep.' : '';
      $('others').hidden = !who.length;
    } catch (_) { /* (Not reached: said again in a moment.) */ }
  }

  setInterval(() => sayOpen(false), 20000);
  document.addEventListener('visibilitychange', () => { if (!document.hidden) sayOpen(false); });
  window.addEventListener('pagehide', () => sayOpen(true));
  window.addEventListener('pageshow', (e) => { if (e.persisted) sayOpen(false); });

  function where(i) {
    const dir = i.dir === '/' ? '' : i.dir.replace(/^\//, '').split('/').join(' › ');
    return dir ? i.place + ' › ' + dir : i.place;
  }

  function showFile() {
    const brand = $('brand').textContent;
    $('name').textContent = current.name;
    $('name').title = current.name;
    $('menu-name').textContent = current.name;
    $('where').textContent = where({ place: current.place, dir: current.dir });
    document.title = current.name + ' - ' + brand;
    // Back to the folder the file is in, with the file selected.
    const dir = current.dir.split('/').filter(Boolean).map((s) => '/' + encodeURIComponent(s)).join('');
    const href = '/#/files/' + encodeURIComponent(current.root) + dir + (current.path ? '?select=' + encodeURIComponent(current.name) : '');
    $('back').href = href;
    $('folder').href = href;
    $('back').setAttribute('aria-label', say('Back to Fileflop').replace('Fileflop', brand));
    $('back').title = $('back').getAttribute('aria-label');
    $('more').setAttribute('aria-label', say('More'));
    $('more').title = say('More');
    $('folder').textContent = say('Show in folder');
  }

  // ───────── the pill ─────────

  /** The editor can be asked to save from here. */
  function canAsk() {
    return !!info && ['wordcraft', 'gridcraft', 'deckcraft', 'pdfcraft'].includes(info.prefix);
  }

  /** Puts Fileflop's part into the free piece of the title row, as much of it as fits; else in its own row. */
  function place() {
    const bar = $('bar');
    // (A new file's words, "Not saved yet", stay longer than its name: the editor's own title calls it "Saved".)
    const levels = draft ? ['', 'no-brand', 'no-brand no-name', 'no-brand no-words no-name'] : ['', 'no-brand', 'no-brand no-words', 'no-brand no-words no-name'];
    if (opened && !$('frame').hidden && !manyPdf) {
      const box = $('frame').getBoundingClientRect();
      // (The fullest that fits anywhere: logo and name of the file matter more than which side it is on.)
      for (const level of levels.filter((l) => !urgent || !l.includes('no-words'))) {
        bar.className = 'bar pill ' + level;
        const width = bar.offsetWidth;
        const gap = gaps.find((g) => width <= g.to - g.from);
        if (gap) {
          // (At the end of the gap nearest the editor's own buttons on the right, as a part of that row.)
          bar.style.setProperty('left', (box.left + gap.to - width) + 'px');
          bar.style.setProperty('top', (box.top + 3) + 'px');
          return;
        }
      }
    }
    bar.style.removeProperty('left');
    bar.style.removeProperty('top');
    bar.className = 'bar strip';
  }

  /** The free pieces of the editor's title row, from a picture the editor makes of itself. */
  async function freeGaps() {
    const w = frame().contentWindow;
    const app = w && w[info.prefix];
    const width = frame().clientWidth;
    if (info.prefix === 'pdfcraft') {
      // (No picture to be had: its row is tabs from the left and its buttons from the right.)
      return width >= 960 ? [{ from: 520, to: width - 320 }] : [];
    }
    if (!app || typeof app.screenshot !== 'function') return [];
    let shot;
    try {
      shot = await app.screenshot({});
    } catch (e) {
      // (DeckCraft 0.21.0's call refuses itself; the request behind it answers.)
      if (typeof app.request !== 'function') throw e;
      shot = await app.request('ui.screenshot', {});
    }
    const data = shot && (shot.base64 || shot.png || shot.data);
    if (typeof data !== 'string') return [];
    const raw = atob(data.replace(/^data:[^,]*,/, ''));
    const picture = await createImageBitmap(new Blob([Uint8Array.from(raw, (c) => c.charCodeAt(0))], { type: 'image/png' }));
    const scale = picture.width / width;
    const canvas = document.createElement('canvas');
    canvas.width = picture.width;
    canvas.height = Math.round(27 * scale);
    const draw = canvas.getContext('2d', { willReadFrequently: true });
    draw.drawImage(picture, 0, Math.round(4 * scale), picture.width, canvas.height, 0, 0, picture.width, canvas.height);
    const dots = draw.getImageData(0, 0, canvas.width, canvas.height).data;
    const count = new Map();
    for (let i = 0; i < dots.length; i += 4) {
      const key = dots[i] << 16 | dots[i + 1] << 8 | dots[i + 2];
      count.set(key, (count.get(key) || 0) + 1);
    }
    const ground = [...count].sort((a, b) => b[1] - a[1])[0][0];
    const taken = (x) => {
      for (let y = 0; y < canvas.height; y++) {
        const i = (y * canvas.width + x) * 4;
        if (Math.abs(dots[i] - (ground >> 16)) + Math.abs(dots[i + 1] - (ground >> 8 & 255)) + Math.abs(dots[i + 2] - (ground & 255)) > 12) return true;
      }
      return false;
    };
    const gaps = [];
    let start = 0;
    for (let x = 0; x <= canvas.width; x++) {
      if (x === canvas.width || taken(x)) {
        // (Room left on both sides, so nothing of the editor is touched or crowded.)
        const from = start / scale + 14;
        const to = x / scale - 14;
        if (to - from > 120) gaps.push({ from, to });
        start = x + 1;
      }
    }
    return gaps;
  }

  async function measure() {
    if (!opened || !info || $('frame').hidden || document.hidden) return;
    if (measuring || pressed) {
      measureAgain = true;
      if (!measuring) measureSoon(900);
      return;
    }
    measuring = true;
    measureAgain = false;
    try {
      const found = await freeGaps();
      // (Right of the middle, where the editors keep their row empty, unless there is much more room left of it.)
      const middle = frame().clientWidth / 2;
      const size = (g) => g.to - g.from + (g.from >= middle - 20 ? 200 : 0);
      gaps = found.sort((a, b) => size(b) - size(a));
    } catch (_) {
      gaps = [];
    } finally {
      measuring = false;
      place();
      if (measureAgain) measureSoon(900);
    }
  }

  /** What the editor shows that the pill must give way to: a slide show, or more PDF files than one. */
  async function lookAtEditor() {
    const w = frame().contentWindow;
    if (!opened || !info || !w) return;
    try {
      if (info.prefix === 'gridcraft') {
        await lookForCell();
      } else if (info.prefix === 'deckcraft') {
        const show = !!(await w.deckcraft.uiInspect({})).showing;
        if (show !== ($('bar').style.getPropertyValue('visibility') === 'hidden')) {
          if (show) menu(false);
          $('bar').style.setProperty('visibility', show ? 'hidden' : 'visible');
          if (!show) measureSoon(600);
        }
      } else if (info.prefix === 'pdfcraft') {
        const title = / — PdfCraft$/.exec(w.document.title);
        // (An edited file's title has " •" after the name.)
        const front = title ? w.document.title.slice(0, title.index).replace(/\s+•$/, '') : '';
        if (!front) return;
        const own = current.handed || current.name;
        // (The first title that is the file's own says that it has arrived.)
        if (!pdfFront && front !== own) return;
        if (front === pdfFront) return;
        pdfFront = front;
        if (front !== own) manyPdf = true;
        showName();
        place();
      }
    } catch (_) { /* (an editor that is gone) */ }
  }

  /** The file the editor has in front: the one Fileflop opened, or another one opened inside it. */
  function showName() {
    const name = manyPdf && pdfFront && pdfFront !== current.alias && !(draft && pdfFront === current.handed) ? pdfFront : current.name;
    $('name').textContent = name;
    $('name').title = name;
    $('menu-name').textContent = name;
  }

  /** The editor shows another file than the one it was given: nothing of it belongs to a new file's draft. */
  function otherInFront() {
    return manyPdf && !!pdfFront && pdfFront !== (current.handed || current.name);
  }

  /** Measured again a moment after something that can move the row. */
  function measureSoon(ms) {
    clearTimeout(measureTimer);
    measureTimer = setTimeout(measure, ms || 400);
  }

  /** The keys of Fileflop inside the editor ("home") go to its part of the row: Alt+Shift+H on Windows and
   *  Linux, Ctrl+Shift+H on a Mac, where Option types signs. No editor and no browser has them there
   *  (Ctrl+Shift+H is WordCraft's on Windows, and Ctrl+Alt is AltGr, which types signs too). */
  const mac = /Mac|iPhone|iPad/.test(navigator.platform);
  function pillKey(e) {
    const ours = mac ? e.ctrlKey && !e.altKey : e.altKey && !e.ctrlKey;
    if (ours && e.shiftKey && !e.metaKey && e.code === 'KeyH' && !e.getModifierState('AltGraph')) {
      e.preventDefault();
      e.stopPropagation();
      window.focus();
      $('back').focus();
    }
  }

  /** Light or dark as Fileflop has it, and the person's language, where the editor takes them from outside. */
  async function dressEditor() {
    const app = frame().contentWindow && frame().contentWindow[info.prefix];
    if (!app || typeof app.execute !== 'function') return;
    // ("light dark" or "normal": the browser's choice.)
    const scheme = getComputedStyle(document.documentElement).colorScheme;
    const dark = scheme === 'dark' || (scheme !== 'light' && matchMedia('(prefers-color-scheme: dark)').matches);
    const calls = {
      wordcraft: [['view.interfaceTheme', { value: dark ? 'dark' : 'light' }]],
      deckcraft: [['view.dark', { on: dark }]],
      gridcraft: [['app.language.set', { language: info.lang || 'en' }]],
    }[info.prefix] || [];
    for (const [what, args] of calls) {
      try { await app.execute(what, args); } catch (_) { /* (an editor that doesn't know it) */ }
    }
    if (info.prefix === 'gridcraft') {
      try {
        // (It only switches, and says what it switched to; what it shows before that isn't said truly.)
        const now = await app.execute('view.darkMode', {});
        if (now && now.on !== dark) await app.execute('view.darkMode', {});
      } catch (_) { /* (as above) */ }
    }
  }

  /** The editor's own title after a draft got its name. */
  function nameInEditor(name) {
    const app = frame().contentWindow && frame().contentWindow[info.prefix];
    if (!app || typeof app.execute !== 'function') return;
    if (info.prefix === 'wordcraft') Promise.resolve(app.execute('file.rename', { name })).catch(() => {});
    measureSoon(1200);
  }

  /** A PDF here has changes Fileflop hasn't got. (PdfCraft's "dirty" stands for all that are open, and a kept
   *  one is clean; `unsent` is what it calls clean all the same.) */
  function moreUnsaved() {
    return (!!info && info.prefix === 'pdfcraft' && editorDirty) || unsent.length > 0;
  }

  /** Saved as the logo's question asked: on to where it led, unless a PDF here is still not saved. */
  async function goOn() {
    const to = goingTo;
    goingTo = '';
    // (The editor says a moment after the save whether anything is left.)
    for (let i = 0; i < 30 && moreUnsaved(); i++) await new Promise((go) => setTimeout(go, 100));
    if (moreUnsaved()) return sayStillUnsaved();
    // (A new file with work that couldn't be kept: another file of the editor's was saved, not this one.)
    if (draft && (notKept || held)) return ask(say('Not everything is saved'), say('Your changes aren\'t saved yet.'), [{ key: 'cancel', text: say('Stay'), main: true }]);
    leaving = true;
    location.href = to;
  }

  function sayStillUnsaved() {
    goingTo = '';
    return ask(say('Not everything is saved'), say('A PDF open here still has changes that aren\'t saved. Bring it to the front and save it.'), [
      { key: 'cancel', text: say('Stay'), main: true },
    ]);
  }

  /** A PDF of the file's own name was opened inside the editor too: which of the two a save is of can't be told. */
  function twin() {
    return [current.name, current.handed, current.alias].some((n) => !!n && picked.has(n));
  }

  /** Something would be lost by leaving. */
  function unsaved() {
    if (draft) return naming || unkept() || saving > 0 || moreUnsaved();
    return ((editorDirty || cellOpen) && !viewing) || saving > 0 || failed || unsent.length > 0;
  }

  /** GridCraft is asked whether a cell is being typed. */
  async function lookForCell() {
    if (!info || info.prefix !== 'gridcraft' || !opened) return;
    try {
      const seen = await frame().contentWindow.gridcraft.uiInspect({});
      const now = seen.mode !== 'Ready' || !!seen.editor;
      if (now !== cellOpen) {
        cellOpen = now;
        setState();
      }
    } catch (_) { /* (an editor that is gone) */ }
  }

  /** The logo: back to Fileflop, asking first when something would be lost. */
  async function leave(href) {
    if (asking) return;
    goingTo = '';
    if (draft && unkept()) {
      await keepNow();
      for (let i = 0; i < 30 && (expected || storing); i++) await new Promise((go) => setTimeout(go, 100));
      await queue;
    }
    await lookForCell();
    if (unsaved()) {
      const can = opened && !viewing && canAsk() && (draft ? draft.may_save : maySave) && !naming;
      const pick = await ask(say('Leave without saving?'), say('Your changes aren\'t saved yet.'), [
        { key: 'cancel', text: say('Stay'), main: !can },
        { key: 'leave', text: say('Leave without saving') },
        ...(can ? [{ key: 'save', text: say('Save'), main: true }] : []),
      ]);
      if (pick === 'save') {
        goingTo = href;
        personSaves();
        return;
      }
      if (pick !== 'leave') return;
    }
    leaving = true;
    location.href = href;
  }

  function menu(open) {
    const box = $('menu');
    box.hidden = !open;
    $('more').setAttribute('aria-expanded', String(open));
    if (!open) return;
    const at = $('more').getBoundingClientRect();
    box.style.setProperty('top', (at.bottom + 6) + 'px');
    box.style.setProperty('left', Math.max(8, Math.min(at.right - box.offsetWidth, innerWidth - box.offsetWidth - 8)) + 'px');
    $('folder').focus();
  }

  /** A whole-page message instead of the editor: a heading, a sentence, and what can be done. */
  function message(title, text, actions) {
    $('loading').hidden = true;
    $('frame').hidden = true;
    $('state').hidden = true;
    menu(false);
    place();
    $('message-title').textContent = title;
    $('message-text').textContent = text;
    const box = $('message-actions');
    box.replaceChildren();
    for (const a of actions || []) box.append(a);
    $('message').hidden = false;
  }

  function linkButton(text, href, main) {
    const a = el('a', text, 'button' + (main ? ' main' : ''));
    a.href = href;
    return a;
  }

  function button(text, main, onClick) {
    const b = el('button', text, main ? 'main' : undefined);
    b.type = 'button';
    b.addEventListener('click', onClick);
    return b;
  }

  function toast(text) {
    const t = $('toast');
    t.textContent = text;
    t.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { t.hidden = true; }, 4000);
  }

  /** Asks, with buttons; resolves with the chosen one's key (the last one, or Escape: "cancel"). */
  function ask(title, text, choices) {
    return new Promise((resolve) => {
      $('dialog-title').textContent = title;
      $('dialog-text').textContent = text;
      const box = $('dialog-actions');
      box.replaceChildren();
      const done = (key) => {
        $('dialog').hidden = true;
        document.removeEventListener('keydown', onKey, true);
        asking = false;
        setState();
        resolve(key);
      };
      const onKey = (e) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          done('cancel');
        }
      };
      for (const c of choices) box.append(button(c.text, c.main, () => done(c.key)));
      document.addEventListener('keydown', onKey, true);
      asking = true;
      setState();
      $('dialog').hidden = false;
      const main = box.querySelector('button.main') || box.querySelector('button');
      if (main) main.focus();
    });
  }

  // ───────── talking to Fileflop ─────────

  async function problemText(r) {
    try {
      const t = (await r.text()).trim();
      if (t && t.length < 400 && !t.startsWith('<')) return t;
    } catch (_) { /* (nothing to read) */ }
    return 'Fileflop answered with an error (' + r.status + ').';
  }

  async function getInfo(root, path) {
    const r = await fetch('/api/edit?' + new URLSearchParams({ root, path }), { credentials: 'same-origin', cache: 'no-store' });
    if (r.status === 401) {
      const e = new Error('Sign in to Fileflop first, then open the file again.');
      e.signIn = true;
      throw e;
    }
    if (!r.ok) throw new Error(await problemText(r));
    return r.json();
  }

  /** The file's bytes; `made`: the copy LibreOffice makes for the editor (an .odp or old .ppt as a .pptx), asked for
   *  again while the server says it is being made. */
  async function getBytes(made) {
    const q = new URLSearchParams({ root: current.root, path: current.path });
    if (!made) q.set('mode', 'raw');
    for (let tries = 0; ; tries++) {
      const r = await fetch((made ? '/api/edit/made?' : '/api/file?') + q, { credentials: 'same-origin', cache: 'no-store' });
      if (made && r.status === 503 && tries < 150) {
        $('loading-text').textContent = 'Making a copy ' + info.editor_name + ' can open';
        await new Promise((go) => setTimeout(go, 2000));
        continue;
      }
      if (!r.ok) {
        const e = new Error(await problemText(r));
        e.asIs = made && !!r.headers.get('X-Fileflop-As-Is');
        throw e;
      }
      if (made) copyNote = r.headers.get('X-Fileflop-Note') || '';
      return r.arrayBuffer();
    }
  }

  /** As `getBytes`; when no copy can be made and the editor reads the file itself, the file as it is. It stays
   *  that way for this page: the editor saves by what it was first handed. */
  async function getFile(made) {
    if (asIs) return getBytes(false);
    try {
      return await getBytes(made);
    } catch (e) {
      if (!e.asIs) throw e;
      asIs = true;
      delete current.handed;
      info.made = false;
      info.note = info.as_is_note;
      return getBytes(false);
    }
  }

  /** Sends a file to the server; the answer, or a conflict to ask about, or an error with plain words. */
  async function put(how, root, dir, name, bytes, stamp) {
    const q = new URLSearchParams({ root, dir, name, how, stamp: how === 'save' ? stamp || current.stamp : '', editor: info.editor });
    let r;
    try {
      r = await fetch('/api/edit/save?' + q, {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'X-Fileflop': me, 'Content-Type': 'application/octet-stream' },
        body: new Blob([bytes]),
      });
    } catch (_) {
      return { error: 'Fileflop couldn\'t be reached. Check the connection and try again.' };
    }
    if (r.status === 409) {
      try {
        return { conflict: await r.json() };
      } catch (_) {
        return { error: 'Fileflop refused the save.' };
      }
    }
    if (r.status === 401) return { error: 'You were signed out. Sign in to Fileflop in another tab, then try again.' };
    if (!r.ok) return { error: await problemText(r) };
    return { saved: await r.json() };
  }

  // ───────── the editor ─────────

  function frame() {
    return $('frame');
  }

  function toEditor(message, transfer) {
    const w = frame().contentWindow;
    if (w) w.postMessage(message, ORIGIN, transfer || []);
  }

  /** The file as it is now: its stamp, asked first (a change meanwhile makes the later save ask), and its bytes. */
  async function readFile() {
    if (draft) {
      const r = await draftCall('file', { id: draft.id });
      draft.stamp = r.headers.get('X-Fileflop-Stamp') || draft.stamp;
      return { stamp: '', bytes: await r.arrayBuffer() };
    }
    const now = await getInfo(current.root, current.path);
    return { stamp: now.stamp, bytes: await getFile(now.made) };
  }

  async function sendFile() {
    try {
      // (The first time it was read already while the editor started; an editor that starts anew gets it fresh.)
      const early = ahead;
      ahead = null;
      const { stamp, bytes } = (early && await early) || await readFile();
      current.stamp = stamp;
      // (A file the editor reads under another name gets that name: its saves of it go beside the file.)
      if (draft || info.prefix === 'pdfcraft') kept = new Uint8Array(bytes.slice(0));
      toEditor({ type: info.prefix + ':open', name: current.handed || current.name, bytes }, [bytes]);
      if (draft) watch(frame().contentWindow);
      const w = frame().contentWindow;
      w.addEventListener('keydown', pillKey, true);
      // (A key that may begin a cell counts at once: closing the tab can't wait for the next look.)
      if (info.prefix === 'gridcraft') {
        w.addEventListener('keydown', (e) => {
          if (e.isTrusted && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !cellOpen) {
            cellOpen = true;
            setState();
          }
        }, true);
      }
      // (Any click or key can change what stands in the title row: measured again once they pause.)
      for (const kind of ['pointerup', 'keyup']) w.addEventListener(kind, () => measureSoon(900), true);
      // (Back at work: a "Save" of the logo's question that never came leads nowhere any more.)
      for (const kind of ['pointerdown', 'keydown']) w.addEventListener(kind, (e) => { if (e.isTrusted) goingTo = ''; }, true);
      // (A second PDF comes by the file picker or by a drop.)
      const second = (files) => {
        if (info.prefix !== 'pdfcraft' || !files || !files.length) return;
        // (Every kind: the editor makes PDFs of other files too.)
        for (const f of files) picked.add(f.name);
        // (What was said before no longer tells which document a name means.)
        if (!sole()) chosen = null;
        if ([...files].some((f) => /\.pdf$/i.test(f.name))) {
          manyPdf = true;
          place();
        }
      };
      w.addEventListener('change', (e) => second(e.target && e.target.files), true);
      w.addEventListener('drop', (e) => second(e.dataTransfer && e.dataTransfer.files), true);
      setInterval(lookAtEditor, 400);
      opened = true;
      // (Behind the waiting picture: the editor takes Fileflop's colours and says where its row is free.)
      await new Promise((go) => setTimeout(go, 600));
      await dressEditor();
      await new Promise((go) => setTimeout(go, 200));
      await measure();
      $('loading').hidden = true;
      showNote();
      setState();
      measureSoon(3000);
      // (A new file is there to be typed in, and its Save to be pressed.)
      if (draft) frame().focus();
    } catch (e) {
      message('The file couldn\'t be read', e.message, [linkButton('Back to Fileflop', '/', true)]);
    }
  }

  function download(name, bytes) {
    const url = URL.createObjectURL(new Blob([bytes]));
    const a = el('a');
    a.href = url;
    a.download = name;
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60000);
  }

  function dirOf(path) {
    const at = path.lastIndexOf('/');
    return at <= 0 ? '/' : path.slice(0, at);
  }

  /** One file the editor handed over: where it goes, asked about when it would replace something else. */
  /** The name of the newer, zipped kind (`x.docx`) when an editor hands a zipped file for the name of an old
   *  binary office file (`x.doc`, `.xls`, `.ppt`, `.pot`, `.pps`, which start otherwise); else null. */
  function newerKind(name, bytes) {
    const m = /\.(doc|xls|ppt|pot|pps)$/i.exec(name);
    if (!m || bytes.length < 4 || bytes[0] !== 0x50 || bytes[1] !== 0x4b) return null;
    const to = { doc: 'docx', xls: 'xlsx', ppt: 'pptx', pot: 'potx', pps: 'ppsx' }[m[1].toLowerCase()];
    return name.slice(0, name.length - m[1].length) + to;
  }

  /** A save of another file than the draft's, opened inside the editor. */
  function isOther(name) {
    return manyPdf && !!name && String(name).split(/[\\/]/).pop() !== (current.handed || current.name);
  }

  async function takeSave(m) {
    let bytes = m.bytes;
    if (bytes instanceof ArrayBuffer) {
      bytes = new Uint8Array(bytes);
    } else if (!(bytes instanceof Uint8Array)) {
      return;
    }
    const given = String(m.name || '').split(/[\\/]/).pop().trim() || current.name;
    const pdf = info.prefix === 'pdfcraft';
    // (A new PDF's own document has the name it was handed over under, not the new file's: "Untitled.pdf" there
    // is one made inside.)
    const own = ((given === current.name && !(draft && current.handed)) || given === current.alias || given === current.handed) && m.export !== true;
    let how;
    let stamp;
    let root = current.root;
    // (Beside the new file's folder, for another file opened inside a new one's editor.)
    let dir = current.dir;
    if (viewing) {
      // Opened to look at: a save is a change of mind, so it is asked about once.
      const pick = await ask('You are viewing this file', 'Nothing is saved while viewing. Switch to editing to save this change?', [
        { key: 'cancel', text: 'Keep viewing' },
        { key: 'edit', text: 'Edit and save', main: true },
      ]);
      if (pick !== 'edit') return;
      stopViewing();
    }
    // (It goes under the file's name, but it may not be that document: it lacks some of what the page has, or a
    // PDF of the same name was picked. Neither the file nor the new file's kept copy is written without asking.)
    const doubt = pdf && own && (!holds(bytes, latest()) || (!draft && twin() && !(chosen && holds(bytes, chosen))));
    // (It already has a copy beside the file: into that one, which it holds all of.)
    const had = doubt ? copies.filter((c) => holds(bytes, c.bytes)).sort((a, b) => b.bytes.length - a.bytes.length)[0] : null;
    let unsure = doubt;
    if (doubt && !had && (draft || maySave)) {
      // (Not in Fileflop while the question is open: closing the tab then warns.)
      notSent(bytes, given);
      setState();
      // (Enter takes "into the file" only when no other PDF here can have that name.)
      const plain = sole();
      const pick = await ask(say('Is this the same PDF?'), say(draft
        ? 'This may not be the PDF you began with: pages may have been deleted or moved, or it may be another PDF. Keep it as this new file?'
        : 'This may not be the PDF as it was opened here: pages may have been deleted or moved, or it may be another PDF of the same name. Save it into "{name}", or beside it?').replace('{name}', current.name), [
        { key: 'cancel', text: say('Don\'t save') },
        { key: 'beside', text: say('Save beside'), main: !plain },
        { key: 'file', text: say(draft ? 'Keep it' : 'Save into the file'), main: plain },
      ]);
      if (pick !== 'file' && pick !== 'beside') {
        goingTo = '';
        failed = true;
        setState();
        return;
      }
      if (pick === 'file') {
        unsure = false;
        noKeep = false;
        chosen = bytes.slice();
        supersedes(bytes, given);
      }
    }
    // (A new file's Save takes the new file only with the document it began, whatever that is called.)
    if (draft && (m.export === true || !pdf || (!unsure && (own || holds(bytes, latest())))) && !isOther(given)) {
      await saveDraft(m, bytes, given, askedAt);
      return;
    }
    // An old .doc, .xls or .ppt is never written over with a file of the newer kind under its old name (a
    // program opening it would go by the name): the save is that file under the newer kind's name, beside it,
    // and the editor's next saves of the old name go there.
    // (So is a save of the name the editor was handed the file under, a .pptm's or an .odp's as a .pptx.)
    const newer = newerKind(given, bytes) || (current.handed && given === current.handed ? given : null);
    const name = newer || given;
    // The opened file is replaced without asking only when the editor saves it under the name it was sent
    // (or last saved as, or the name it knows a copy by that was stored under another) and says it isn't an
    // export. Anything else is a file of its own beside it.
    const isDoc = !unsure && !draft && (name === current.name || (!newer && name === current.alias)) && m.export !== true;
    const becomesDoc = !unsure && (isDoc || (newer !== null && own) || m.saveAs === true || m.export === false);
    const target = isDoc || unsure ? current.name : name;
    if (!maySave) {
      if (!info.copies) {
        const pick = await ask('This can\'t be saved here', info.why || 'You can look at this file, but not save it.', [
          { key: 'download', text: 'Download it' },
          { key: 'cancel', text: 'Close', main: true },
        ]);
        if (pick === 'download') download(target, bytes);
        return;
      }
      how = 'keep';
    } else {
      how = isDoc ? 'save' : unsure ? 'copy' : 'new';
    }
    // (Not in Fileflop until a write says so.)
    if (pdf && m.export !== true) notSent(bytes, given);
    let into = target;
    if (had && how === 'copy') {
      how = 'save';
      root = had.root;
      dir = dirOf(had.path);
      into = had.name;
      stamp = had.stamp;
    }
    saving++;
    setState();
    try {
      for (;;) {
        const answer = await put(how, root, dir, into, bytes, stamp);
        if (answer.saved) {
          const s = answer.saved;
          failed = false;
          savedOnce = true;
          arrivedAll(bytes);
          if (unsure && how !== 'keep') {
            const copy = { root: s.root, path: s.path, name: s.name, stamp: s.stamp, bytes: bytes.slice() };
            if (had) Object.assign(had, copy);
            else copies.push(copy);
          }
          if (becomesDoc) {
            kept = bytes.slice();
            // (Stored under another name than the editor gave it: its next saves of that name come here.)
            current = { root: s.root, path: s.path, dir: dirOf(s.path), name: s.name, alias: s.name === given ? undefined : given, stamp: s.stamp, place: how === 'keep' ? 'My files' : current.place };
            if (how === 'keep') {
              maySave = true;
              $('note').hidden = true;
            }
            showFile();
            sayOpen(false);
          }
          // (A copy beside a twin keeps the editor's own name.)
          toEditor({ type: info.prefix + ':saved', name: unsure ? given : s.name });
          if (unsure && how !== 'keep') {
            goingTo = '';
            toast(say('Saved') + ' "' + s.name + '"');
            return;
          }
          // (The logo's "Save": on, once no PDF here is left unsaved; it stays and says so otherwise.)
          if (goingTo && (becomesDoc || manyPdf)) return goOn();
          // (An export or another file of the editor's: a file of its own beside the one being edited.)
          if (!becomesDoc && how === 'new') toast('Saved "' + s.name + '" beside it');
          else if (!(isDoc && how === 'save')) toast(s.text);
          return;
        }
        if (answer.conflict) {
          const c = answer.conflict;
          let pick;
          if (c.conflict === 'changed') {
            pick = await ask('Someone else changed this file', c.text + ' Which version should stay?', [
              { key: 'cancel', text: 'Keep theirs' },
              { key: 'copy', text: 'Save mine as a copy' },
              { key: 'overwrite', text: 'Keep mine', main: true },
            ]);
          } else if (c.conflict === 'gone') {
            pick = await ask('The file isn\'t there any more', c.text, [
              { key: 'cancel', text: 'Don\'t save' },
              { key: 'copy', text: 'Save as a copy' },
              { key: 'new', text: 'Save it here again', main: true },
            ]);
          } else {
            pick = await ask('A file with this name exists', c.text + ' Replace it? The old one goes to the trash.', [
              { key: 'cancel', text: 'Don\'t save' },
              { key: 'copy', text: 'Keep both' },
              { key: 'replace', text: 'Replace it', main: true },
            ]);
          }
          if (pick === 'cancel') {
            goingTo = '';
            failed = true;
            return;
          }
          how = pick;
          continue;
        }
        failed = true;
        goingTo = '';
        setState();
        const pick = await ask('Not saved', answer.error, [
          { key: 'download', text: 'Download it' },
          { key: 'cancel', text: 'Close' },
          { key: 'again', text: 'Try again', main: true },
        ]);
        if (pick === 'again') continue;
        if (pick === 'download') download(target, bytes);
        return;
      }
    } finally {
      saving--;
      setState();
    }
  }

  /** Handed over and not in Fileflop yet. */
  function notSent(bytes, name) {
    handedAs.set(bytes, name);
    if (!unsent.includes(bytes)) unsent.push(bytes);
  }

  /** The person said these bytes are the file: what that document handed over before is no longer waited for.
   *  Only when no other PDF here can have its name, which is all that tells documents apart. */
  function supersedes(bytes, name) {
    if (sole()) unsent = unsent.filter((had) => had === bytes || handedAs.get(had) !== name);
  }

  /** Handed over to keep, and not put over the new file's kept copy: remembered as not saved. */
  function notTheFile(other, at, name) {
    const before = unsent.length;
    unsent = unsent.filter((had) => !holds(other, had));
    const first = unsent.length === before;
    notSent(other, name);
    manyPdf = true;
    keptEdits = Math.max(keptEdits, at);
    arrived();
    place();
    if (first) toast(say('This other PDF isn\'t kept by itself. Save it to keep it.'));
    setState();
    if (wanted) {
      wanted = false;
      personSaves();
    }
  }

  function askToKeep(bytes, at, name) {
    storing++;
    arrived();
    queue = queue.then(async () => {
      const pick = await ask(say('Is this the same PDF?'), say('This may not be the PDF you began with: pages may have been deleted or moved, or it may be another PDF. Keep it as this new file?'), [
        { key: 'cancel', text: say('Don\'t keep it'), main: !sole() },
        { key: 'file', text: say('Keep it'), main: sole() },
      ]);
      if (pick === 'file') {
        chosen = bytes.slice();
        supersedes(bytes, name);
        await keep(bytes, at);
        toEditor({ type: info.prefix + ':saved', name: current.handed || current.name });
      } else {
        noKeep = true;
        notTheFile(bytes, at, name);
      }
    }).catch(() => {
      failed = true;
      setState();
    }).then(() => {
      if (!--storing && wanted && !expected) {
        wanted = false;
        personSaves();
      }
    });
  }

  function onMessage(e) {
    // Only the editor's frame, only on Fileflop's own address, only its own messages.
    if (e.source !== frame().contentWindow || e.origin !== ORIGIN || !info) return;
    const m = e.data;
    if (!m || typeof m !== 'object' || typeof m.type !== 'string' || !m.type.startsWith(info.prefix + ':')) return;
    switch (m.type.slice(info.prefix.length + 1)) {
      case 'ready':
        clearTimeout(startTimer);
        clearTimeout(slowTimer);
        sendFile();
        break;
      case 'save': {
        answered = Date.now();
        // (Asked for to keep the work, or the person's own?)
        const mine = draft && expected && m.export !== true && m.saveAs !== true && m.bytes ? expected : null;
        // (Asked for to keep the new file, and PdfCraft handed over another PDF: it isn't put over the kept copy.
        // One that may be the same, written anew, is asked about once.)
        if (mine && info.prefix === 'pdfcraft') {
          const other = new Uint8Array(m.bytes.slice(0));
          const name = String(m.name || '').split(/[\\/]/).pop();
          if (isOther(m.name) || (current.handed && m.name && m.name !== current.handed)) {
            notTheFile(other, mine.at, name);
            break;
          }
          if (!holds(other, latest())) {
            if (noKeep) notTheFile(other, mine.at, name);
            else askToKeep(other, mine.at, name);
            break;
          }
        }
        const kept_ = mine && !isOther(m.name) ? mine : null;
        if (kept_) {
          storing++;
          arrived();
        }
        queue = queue.then(() => kept_ ? keep(new Uint8Array(m.bytes), kept_.at).then(() => toEditor({ type: info.prefix + ':saved', name: current.handed || current.name })) : takeSave(m)).catch(() => {
          failed = true;
          setState();
        }).then(() => {
          // (A Save that waited for it.)
          if (kept_ && !--storing && wanted && !expected) {
            wanted = false;
            personSaves();
          }
        });
        break;
      }
      case 'dirty':
        editorDirty = m.dirty === true;
        if (editorDirty) failed = false;
        if (draft && editorDirty) {
          changed = true;
          edits++;
          lastInput = Date.now();
        }
        setState();
        break;
      case 'failed':
        clearTimeout(startTimer);
        clearTimeout(slowTimer);
        message(info.editor_name + ' couldn\'t start', (typeof m.error === 'string' && m.error ? m.error + ' ' : '') + 'Your browser may lack what it needs (WebGPU or WebGL2). Try another browser.', [linkButton('Back to Fileflop', '/', true)]);
        break;
      default:
        break;
    }
  }

  let startTimer = 0;
  let slowTimer = 0;

  async function start() {
    // (Fileflop's own logo in the theme's colours; "Like the system" has one for a dark one.)
    if (matchMedia('(prefers-color-scheme: dark)').matches) {
      for (const img of document.querySelectorAll('img.logo')) {
        if (img.getAttribute('src') === '/edit/logo.png') img.src = '/edit/logo.png?dark=1';
      }
    }
    setState();
    const root = params.get('root') || '';
    const path = params.get('path') || '';
    const fresh = params.get('draft') || params.get('new');
    if (!fresh && (!root || !path)) {
      message('Nothing to open', 'Open a file from Fileflop with "Edit in", in the file\'s menu.', [linkButton('Back to Fileflop', '/', true)]);
      return;
    }
    $('name').textContent = path.split('/').pop();
    try {
      if (fresh) {
        draft = await openDraft();
        if (draft.saved) {
          // (It is a file by now: that is what opens.)
          leaving = true;
          location.replace('/edit?' + new URLSearchParams({ root: draft.saved.root, path: draft.saved.path }));
          return;
        }
        if (!draft.editor) throw new Error('No editor for .' + draft.ext + ' files is set up here.');
        info = draft;
      } else {
        info = await getInfo(root, path);
      }
    } catch (e) {
      if (e.signIn) {
        message('Sign in first', e.message, [linkButton('Go to Fileflop', '/', true)]);
      } else {
        message('This file can\'t be opened here', e.message, [linkButton('Back to Fileflop', '/', true)]);
      }
      return;
    }
    if (draft) {
      const place = say((draft.places.find((p) => p.id === draft.root) || {}).name || '');
      current = { root: draft.root, path: '', dir: draft.dir, name: say('Untitled') + '.' + draft.ext, stamp: '', place };
      // (A draft with work in it: it was kept before.)
      changed = !!draft.changed;
      $('save').textContent = say('Save as…');
      $('save').hidden = !draft.may_save;
      setInterval(() => { if (draft) keeper(); }, 700);
      document.addEventListener('visibilitychange', () => { if (document.hidden) keepNow(); });
    } else {
      current = { root: info.root, path: info.path, dir: info.dir, name: info.name, stamp: info.stamp, place: info.place };
    }
    if (info.handed && info.handed !== info.name) current.handed = info.handed;
    // (A new PDF is handed over under a name the editor never makes up, unlike "Untitled.pdf", File > New's.)
    if (draft && info.prefix === 'pdfcraft') current.handed = 'New PDF.pdf';
    if (!draft) $('save').textContent = say('Save');
    $('save').addEventListener('click', personSaves);
    $('edit').textContent = say('Edit');
    maySave = info.may_save;
    showFile();
    sayOpen(false);
    if (viewing) {
      $('edit').hidden = false;
      $('edit').addEventListener('click', stopViewing);
    }
    showNote();
    $('loading-text').textContent = 'Starting ' + info.editor_name;
    setState();
    window.addEventListener('message', onMessage);
    const f = frame();
    f.setAttribute('sandbox', 'allow-scripts allow-same-origin allow-downloads allow-popups allow-popups-to-escape-sandbox');
    f.setAttribute('allow', 'clipboard-read; clipboard-write; fullscreen');
    f.title = info.editor_name;
    // (`mode=view` is for an editor that knows a look-only way of showing a file; one that doesn't ignores it.)
    // (`embedded=1`: an editor that knows it leaves out its links to its own community; here it is a part of
    // Fileflop, not a product of its own.)
    const asked = { host: 'parent', author: info.author, embedded: '1' };
    if (viewing) asked.mode = 'view';
    f.src = '/editors/' + encodeURIComponent(info.editor) + '/?' + new URLSearchParams(asked);
    ahead = (draft ? readFile() : getFile(info.made).then((bytes) => ({ stamp: info.stamp, bytes }))).catch(() => null);
    // (An editor not in the browser's cache yet is up to 25 MB: on a slow line that takes minutes.)
    slowTimer = setTimeout(() => {
      $('loading-text').textContent = 'Downloading ' + info.editor_name + '. Only the first time takes this long';
    }, 4000);
    startTimer = setTimeout(() => {
      message(info.editor_name + ' didn\'t start', 'It didn\'t answer within five minutes. Reload to try again; if it stays like this, an admin can check its files in the control panel, under Editors.', [
        button('Reload', true, () => location.reload()),
        linkButton('Back to Fileflop', '/'),
      ]);
    }, 300000);
  }

  // (A draft nothing was done in is thrown away when its tab goes.)
  // (The server decides: one that anything was ever kept in stays.)
  // (Back on the line: what couldn't be stored goes at once.)
  window.addEventListener('online', () => { if (held) held.when = 0; });

  window.addEventListener('pagehide', () => {
    if (draft && !changed && opened) draftCall('drop', { id: draft.id, untouched: '1' }, '', { keepalive: true }).catch(() => {});
  });

  window.addEventListener('beforeunload', (e) => {
    if (!leaving && unsaved()) {
      e.preventDefault();
      e.returnValue = '';
    }
  });

  // (Save pressed while this page has the keys, not the editor: the editor's Save, not the browser's.)
  document.addEventListener('keydown', (e) => {
    if (!info || !(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== 's') return;
    e.preventDefault();
    if (!asking && opened && !e.repeat && canAsk()) personSaves();
  });

  for (const id of ['back', 'folder']) {
    $(id).addEventListener('click', (e) => {
      // (A new tab or window loses nothing.)
      if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey) return;
      e.preventDefault();
      menu(false);
      leave($(id).href);
    });
  }
  $('more').addEventListener('click', () => menu($('menu').hidden));
  document.addEventListener('keydown', (e) => {
    pillKey(e);
    if (e.key !== 'Escape' || asking || !$('dialog').hidden) return;
    if (!$('menu').hidden) {
      menu(false);
      $('more').focus();
    } else if ($('bar').contains(document.activeElement)) {
      frame().focus();
    }
  });
  document.addEventListener('pointerdown', (e) => {
    if (!$('menu').contains(e.target) && !$('more').contains(e.target)) menu(false);
  });
  // (The editor's frame taking a click doesn't reach this page.)
  window.addEventListener('blur', () => menu(false));
  new ResizeObserver(() => {
    menu(false);
    place();
    measureSoon();
  }).observe(document.querySelector('.stage'));

  start().then(() => {
    // (Opened again on the file a draft became.)
    const lang = params.get('saved');
    if (!lang || !current) return;
    const at = ['nl', 'de', 'fr', 'es'].indexOf(lang);
    const newer = params.get('other') && at >= 0 ? WORDS[NEWER][at] : params.get('other') ? NEWER : '';
    toast((at >= 0 ? WORDS.Saved[at] : 'Saved') + ' "' + current.name + '"' + (newer ? '. ' + newer : ''));
    history.replaceState(null, '', '/edit?' + new URLSearchParams({ root: current.root, path: current.path }));
  });
})();
