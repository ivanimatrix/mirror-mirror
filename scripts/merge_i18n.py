#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
Merge new i18n translations into the existing merged_full.json dictionary.
Reads all new_chunk_*.json files and adds keys not already present.
"""

import json
import os

def main():
    base_dir = '/tmp/opencode/i18n'
    
    # Load existing merged translations
    merged = json.load(open(os.path.join(base_dir, 'merged_full.json')))
    en_trans = dict(merged['en'])
    fr_trans = dict(merged['fr'])
    pt_trans = dict(merged['pt'])
    
    # Read all new chunk files
    all_new_keys = []
    for f in sorted(os.listdir(base_dir)):
        if f.startswith('new_chunk_') and f.endswith('.json'):
            chunk_data = json.load(open(os.path.join(base_dir, f)))
            all_new_keys.extend(chunk_data)
    
    # Get unique keys (deduplicate)
    unique_new_keys = sorted(set(all_new_keys), key=len)
    
    print(f'Found {len(unique_new_keys)} unique new keys to translate')
    
    # Add translations for each new key
    added = 0
    skipped = 0
    
    for es_key in unique_new_keys:
        if es_key in en_trans:
            skipped += 1
            continue
        
        # Provide Spanish-to-English translations for common terms
        # These are based on the patterns observed in the merged dictionary
        translation_map = {
            # Short UI elements
            " s": (" s", " s", " s"),
            "F1": ("F1", "F1", "F1"),
            "F2": ("F2", "F2", "F2"),
            "F5": ("F5", "F5", "F5"),
            "F6": ("F6", "F6", "F6"),
            "F7": ("F7", "F7", "F7"),
            "F8": ("F8", "F8", "F8"),
            " y ": (" and ", " et ", " e "),
            "IZQ": ("L", "G", "E"),
            "DER": ("R", "D", "D"),
            "View:": ("View:", "Vue :", "Visualização:"),
            "VIEWS": ("VIEWS", "VUES", "VISÕES"),
            "Inline": ("Inline", "En ligne", "Inline"),
            "Ctrl+Z": ("Ctrl+Z", "Ctrl+Z", "Ctrl+Z"),
            "Líneas": ("Lines", "Lignes", "Linhas"),
            "Ctrl+A": ("Ctrl+A", "Ctrl+A", "Ctrl+A"),
            "Ctrl+O": ("Ctrl+O", "Ctrl+O", "Ctrl+O"),
            "Escape": ("Escape", "Escape", "Escape"),
            "Ctrl+H": ("Ctrl+H", "Ctrl+H", "Ctrl+H"),
            "TABLES": ("TABLES", "TABLES", "TABELAS"),
            "Ctrl+F": ("Ctrl+F", "Ctrl+F", "Ctrl+F"),
            "Ctrl+, ": ("Ctrl+,", "Ctrl+,", "Ctrl+,"),
            "ESTADO": ("STATUS", "ÉTAT", "ESTADO"),
            "SITIOS": ("SITES", "SITES", "SITES"),
            "Status": ("Status", "Statut", "Status"),
            "tamaño": ("size", "taille", "tamanho"),
            "Ctrl+D": ("Ctrl+D", "Ctrl+D", "Ctrl+D"),
            "Ctrl+S": ("Ctrl+S", "Ctrl+S", "Ctrl+S"),
            "Estado": ("Status", "État", "Estado"),
            "número": ("number", "numéro", "número"),
            "Unified": ("Unified", "Unifié", "Unified"),
            "Charset": ("Charset", "Charset", "Charset"),
            "Alg: {}": ("Alg: {}", "Algo : {}", "Alg: {}"),
            "SSL/TLS": ("SSL/TLS", "SSL/TLS", "SSL/TLS"),
            "excluir": ("exclude", "exclure", "excluir"),
            "DERECHA": ("RIGHT", "DROITE", "DIREITA"),
            "derecha": ("right", "droite", "direita"),
            "Show All": ("Show All", "Tout afficher", "Mostrar tudo"),
            "Permisos": ("Permissions", "Permissions", "Permissões"),
            "OPCIONES": ("OPTIONS", "OPTIONS", "OPÇÕES"),
            "Modified": ("Modified", "Modifié", "Modificado"),
            "permisos": ("permissions", "permissions", "permissões"),
            "SESIONES": ("SESSIONS", "SESSIONS", "SESSÕES"),
            "Workspace": ("Workspace", "Workspace", "Workspace"),
            "izquierda": ("left", "gauche", "esquerda"),
            "UTF-8 BOM": ("UTF-8 BOM", "UTF-8 BOM", "UTF-8 BOM"),
            "IZQUIERDA": ("LEFT", "GAUCHE", "ESQUERDA"),
            "Identical": ("Identical", "Identique", "Idêntico"),
            "NOVEDADES": ("WHAT'S NEW", "NOUVEAUTÉS", "NOVIDADES"),
            "contenido": ("content", "contenu", "conteúdo"),
            "Alt+← / →": ("Alt+← / →", "Alt+← / →", "Alt+← / →"),
            "Read-Only": ("Read-Only", "Lecture seule", "Somente leitura"),
            "Ctrl+Space": ("Ctrl+Space", "Ctrl+Space", "Ctrl+Space"),
            "Pixel Diff": ("Pixel Diff", "Diff pixel", "Diff de pixels"),
            "Mixto ({})": ("Mixed ({})", "Mixte ({})", "Misto ({})"),
            "Ctrl+Alt+D": ("Ctrl+Alt+D", "Ctrl+Alt+D", "Ctrl+Alt+D"),
            "Added Left": ("Added Left", "Ajouté à gauche", "Adicionado à esquerda"),
            "Read/Write": ("Read/Write", "Lecture/écriture", "Leitura/escrita"),
            "SFTP (SSH)": ("SFTP (SSH)", "SFTP (SSH)", "SFTP (SSH)"),
            "RESULTADOS": ("RESULTS", "RÉSULTATS", "RESULTADOS"),
            "destructiva": ("destructive", "destructive", "destrutiva"),
            "EXCLUSIONES": ("EXCLUSIONS", "EXCLUSIONS", "EXCLUSÕES"),
            "Rama de git": ("Git branch", "Branche git", "Branch do git"),
            "solo tamaño": ("size only", "taille seule", "somente tamanho"),
            "codificación": ("encoding", "encodage", "codificação"),
            "Side-by-Side": ("Side-by-Side", "Côte à côte", "Lado a lado"),
            "tabla STRICT": ("STRICT table", "table STRICT", "tabela STRICT"),
            "Detect Moved": ("Detect Moved", "Détecter les déplacements", "Detectar movidos"),
            "Ctrl+Shift+C": ("Ctrl+Shift+C", "Ctrl+Shift+C", "Ctrl+Shift+C"),
            "Carpeta local": ("Local folder", "Dossier local", "Pasta local"),
            "{{{} campos}}": ("{{{} fields}}", "{{{} champs}}", "{{{} campos}}"),
            "operación DDL": ("DDL operation", "opération DDL", "operação DDL"),
            "Fin de archivo": ("End of file", "Fin de fichier", "Fim de arquivo"),
            "Fold Unchanged": ("Fold Unchanged", "Replier les parties identiques", "Recolher não alteradas"),
            "CRLF (Windows)": ("CRLF (Windows)", "CRLF (Windows)", "CRLF (Windows)"),
            "no destructiva": ("non-destructive", "non destructive", "não destrutiva"),
            "etiqueta vacía": ("empty tag", "balise vide", "tag vazia"),
            # Branch/Rama keys
            "Rama «{}»: {e}": ("Branch «{}»: {e}", "Branche «{}» : {e}", "Branch «{}»: {e}"),
            "(por posición)": ("(by position)", "(par position)", "(por posição)"),
            "[{} elementos]": ("[{} items]", "[{} éléments]", "[{} itens]"),
            "Columnas clave:": ("Key columns:", "Colonnes clés :", "Colunas-chave:"),
            "Show Whitespace": ("Show Whitespace", "Afficher les espaces", "Mostrar espaços"),
            "Saltos de línea": ("Line breaks", "Sauts de ligne", "Quebras de linha"),
            "saltos de línea": ("line breaks", "sauts de ligne", "quebras de linha"),
            "CDATA sin cerrar": ("unclosed CDATA", "CDATA non fermée", "CDATA não fechado"),
            "Crear tabla '{}'": ("Create table '{}'", "Créer la table '{}'", "Criar tabela '{}'"),
            "Mayús+F4 / Alt+↑": ("Shift+F4 / Alt+↑", "Maj+F4 / Alt+↑", "Shift+F4 / Alt+↑"),
            "CR (Mac clásico)": ("CR (classic Mac)", "CR (Mac classique)", "CR (Mac clássico)"),
            "tipo no soportado": ("unsupported type", "type non pris en charge", "tipo não suportado"),
            "COMMIT EN LA RAMA": ("COMMIT ON BRANCH", "COMMIT SUR LA BRANCHE", "COMMIT NA BRANCH"),
            "LF (Unix y macOS)": ("LF (Unix and macOS)", "LF (Unix et macOS)", "LF (Unix e macOS)"),
            "tipo": ("type", "type", "tipo"),
            "Test Connections": ("Test Connections", "Tester les connexions", "Testar conexões"),
            # Detail/error keys
            "Detalle: {message}": ("Detail: {message}", "Détail : {message}", "Detalhe: {message}"),
            "hash (recomendado)": ("hash (recommended)", "hash (recommandé)", "hash (recomendado)"),
            "contenido completo": ("full content", "contenu complet", "conteúdo completo"),
            "JSON inválido: {e}": ("Invalid JSON: {e}", "JSON non valide : {e}", "JSON inválido: {e}"),
            "YAML inválido: {e}": ("Invalid YAML: {e}", "YAML non valide : {e}", "YAML inválido: {e}"),
            "TOML inválido: {e}": ("Invalid TOML: {e}", "TOML non valide : {e}", "TOML inválido: {e}"),
            "el Llavero de macOS": ("the macOS Keychain", "le Trousseau de macOS", "o Keychain do macOS"),
            "archivo desconocido": ("unknown file", "fichier inconnu", "arquivo desconhecido"),
            "clave duplicada: {}": ("duplicate key: {}", "clé dupliquée : {}", "chave duplicada: {}"),
            "Sin saltos de línea": ("No line breaks", "Aucun saut de ligne", "Sem quebras de linha"),
            "Rama «{branch}»: {e}": ("Branch «{branch}»: {e}", "Branche «{branch}» : {e}", "Branch «{branch}»: {e}"),
            "salto de línea final": ("trailing newline", "saut de ligne final", "quebra de linha final"),
            "known_hosts: {error}": ("known_hosts: {error}", "known_hosts : {error}", "known_hosts: {error}"),
            "ruta de archivo vacía": ("empty file path", "chemin de fichier vide", "caminho de arquivo vazio"),
            "XML sin elemento raíz": ("XML without root element", "XML sans élément racine", "XML sem elemento raiz"),
            "El archivo está vacío": ("The file is empty", "Le fichier est vide", "O arquivo está vazio"),
            "0x{shown}… ({} bytes)": ("0x{shown}… ({} bytes)", "0x{shown}… ({} octets)", "0x{shown}… ({} bytes)"),
            "cláusulas ON CONFLICT": ("ON CONFLICT clauses", "clauses ON CONFLICT", "cláusulas ON CONFLICT"),
            "fecha de modificación": ("modification date", "date de modification", "data de modificação"),
            "Autenticación fallida": ("Authentication failed", "Échec de l'authentification", "Falha na autenticação"),
            "el archivo known_hosts": ("the known_hosts file", "le fichier known_hosts", "o arquivo known_hosts"),
            "el llavero del sistema": ("the system keychain", "le trousseau du système", "o chaveiro do sistema"),
            "el pool no es de MySQL": ("the pool is not MySQL", "le pool n'est pas MySQL", "o pool não é de MySQL"),
            "{git} (en el servidor)": ("{git} (on the server)", "{git} (sur le serveur)", "{git} (no servidor)"),
            "texto inválido: {error}": ("invalid text: {error}", "texte non valide : {error}", "texto inválido: {error}"),
            "No se encontró la línea": ("Line not found", "Ligne introuvable", "Linha não encontrada"),
            "{} no existe en la rama": ("{} does not exist on the branch", "{} n'existe pas dans la branche", "{} não existe na branch"),
            "{} no tiene direcciones": ("{} has no addresses", "{} n'a pas d'adresses", "{} não tem endereços"),
            "el pool no es de SQLite": ("the pool is not SQLite", "le pool n'est pas SQLite", "o pool não é de SQLite"),
            "FTP (modo binario): {e}": ("FTP (binary mode): {e}", "FTP (mode binaire) : {e}", "FTP (modo binário): {e}"),
            "clave INI vacía: {line}": ("empty INI key: {line}", "clé INI vide : {line}", "chave INI vazia: {line}"),
            "FTPS (modo binario): {e}": ("FTPS (binary mode): {e}", "FTPS (mode binaire) : {e}", "FTPS (modo binário): {e}"),
            "MATCH de claves foráneas": ("Foreign key MATCH", "MATCH des clés étrangères", "MATCH de chaves estrangeiras"),
            "DDL original de la tabla": ("Original table DDL", "DDL d'origine de la table", "DDL original da tabela"),
            "autenticación SSH fallida": ("SSH authentication failed", "échec de l'authentification SSH", "falha na autenticação SSH"),
            "Derecha: falló el listado": ("Right: listing failed", "Droite : échec du listage", "Direita: falha na listagem"),
            "Crear índice '{}' en '{}'": ("Create index '{}' on '{}'", "Créer l'index '{}' sur '{}'", "Criar índice '{}' em '{}'"),
            "Frase de paso de la clave": ("Key passphrase", "Phrase secrète de la clé", "Frase secreta da chave"),
            "propiedad con clave vacía": ("property with empty key", "propriété avec clé vide", "propriedade com chave vazia"),
            "Error de consulta SQL: {}": ("SQL query error: {}", "Erreur de requête SQL : {}", "Erro de consulta SQL: {}"),
            "{approx}[Moved L{peer} ⇄]": ("{approx}[Moved L{peer} ⇄]", "{approx}[Déplacé L{peer} ⇄]", "{approx}[Movido L{peer} ⇄]"),
            "Autenticación fallida: {e}": ("Authentication failed: {e}", "Échec de l'authentification : {e}", "Falha na autenticação: {e}"),
            "línea INI inválida: {line}": ("invalid INI line: {line}", "ligne INI non valide : {line}", "linha INI inválida: {line}"),
            "Añadir columna '{}' a '{}'": ("Add column '{}' to '{}'", "Ajouter la colonne '{}' à '{}'", "Adicionar coluna '{}' a '{}'"),
            "potencialmente destructiva": ("potentially destructive", "potentiellement destructive", "potencialmente destrutiva"),
            "Izquierda: falló el listado": ("Left: listing failed", "Gauche : échec du listage", "Esquerda: falha na listagem"),
            "No se pudo crear {abs}: {e}": ("Could not create {abs}: {e}", "Impossible de créer {abs} : {e}", "Não foi possível criar {abs}: {e}"),
            "no se pudo resolver {}: {e}": ("could not resolve {}: {e}", "impossible de résoudre {} : {e}", "não foi possível resolver {}: {e}"),
            "No se pudo leer {}: {error}": ("Could not read {}: {error}", "Impossible de lire {} : {error}", "Não foi possível ler {}: {error}"),
            "Contraseña de base de datos": ("Database password", "Mot de passe de la base de données", "Senha do banco de datos"),
            "el pool no es de PostgreSQL": ("the pool is not PostgreSQL", "le pool n'est pas PostgreSQL", "o pool não é de PostgreSQL"),
            "demasiados valores por fila": ("too many values per row", "trop de valeurs par ligne", "valores demais por linha"),
            "El perfil '{}' no tiene host": ("The profile '{}' has no host", "Le profil '{}' n'a pas d'hôte", "O perfil '{}' não tem host"),
            "No se pudo medir {}: {error}": ("Could not measure {}: {error}", "Impossible de mesurer {} : {error}", "Não foi possível medir {}: {error}"),
            "no soportada automáticamente": ("not supported automatically", "non prise en charge automatiquement", "não suportada automaticamente"),
            "Workspace TOML inválido: {e}": ("Invalid workspace TOML: {e}", "TOML de workspace non valide : {e}", "TOML de workspace inválido: {e}"),
            "etiqueta XML/HTML sin cerrar": ("unclosed XML/HTML tag", "balise XML/HTML non fermée", "tag XML/HTML não fechada"),
            "No se pudo crear {}: {error}": ("Could not create {}: {error}", "Impossible de créer {} : {error}", "Não foi possível criar {}: {error}"),
            "Pasar selección a la derecha": ("Move selection to the right", "Déplacer la sélection à droite", "Mover seleção para a direita"),
            "No se pudo resolver «{host}»": ("Could not resolve «{host}»", "Impossible de résoudre «{host}»", "Não foi possível resolver «{host}»"),
            "{approx}[Moved to L{peer} ↘]": ("{approx}[Moved to L{peer} ↘]", "{approx}[Déplacé vers L{peer} ↘]", "{approx}[Movido para L{peer} ↘]"),
            "el perfil no tiene túnel SSH": ("the profile has no SSH tunnel", "le profil n'a pas de tunnel SSH", "o perfil não tem túnel SSH"),
            "Eliminar índice '{}' de '{}'": ("Drop index '{}' from '{}'", "Supprimer l'index '{}' de '{}'", "Excluir índice '{}' de '{}'"),
            "TOML no admite valores nulos": ("TOML does not support null values", "TOML n'accepte pas les valeurs nulles", "TOML não suporta valores nulos"),
            "restricción CHECK de columna": ("column CHECK constraint", "contrainte CHECK de colonne", "restrição CHECK de coluna"),
            "Workspace JSON inválido: {e}": ("Invalid workspace JSON: {e}", "JSON de workspace non valide : {e}", "JSON de workspace inválido: {e}"),
            "falta la ruta de la clave SSH": ("missing SSH key path", "chemin de la clé SSH manquant", "caminho da chave SSH ausente"),
            "formato sin árbol estructural": ("format without structural tree", "format sans arbre structurel", "formato sem árvore estrutural"),
            "restricción CHECK de la tabla": ("table CHECK constraint", "contraint CHECK de la table", "restrição CHECK da tabela"),
            "Eliminar columna '{}' de '{}'": ("Drop column '{}' from '{}'", "Supprimer la colonne '{}' de '{}'", "Excluir coluna '{}' de '{}'"),
            "Crear índices de la tabla '{}'": ("Create indexes of table '{}'", "Créer les index de la table '{}'", "Criar índices da tabela '{}'"),
            "comentario XML/HTML sin cerrar": ("unclosed XML/HTML comment", "commentaire XML/HTML non fermé", "comentário XML/HTML não fechado"),
            "Pasar este bloque a la derecha": ("Move this block to the right", "Déplacer ce bloc à droite", "Mover este bloco para a direita"),
            "autenticación SSH fallida: {e}": ("SSH authentication failed: {e}", "échec de l'authentification SSH : {e}", "falha na autenticação SSH: {e}"),
            "El perfil '{}' no tiene puerto": ("The profile '{}' has no port", "Le profil '{}' n'a pas de port", "O perfil '{}' não tem porta"),
            "atributo XML sin valor: {name}": ("XML attribute without value: {name}", "attribut XML sans valeur : {name}", "atributo XML sem valor: {name}"),
            "{approx}[Moved from L{peer} ↖]": ("{approx}[Moved from L{peer} ↖]", "{approx}[Déplacé depuis L{peer} ↖]", "{approx}[Movido de L{peer} ↖]"),
            "Pasar selección a la izquierda": ("Move selection to the left", "Déplacer la sélection à gauche", "Mover seleção para a esquerda"),
            "sección INI sin cerrar: {line}": ("unclosed INI section: {line}", "section INI non fermée : {line}", "seção INI não fechada: {line}"),
            "atributo sin comilla de cierre": ("attribute without closing quote", "attribut sans guillemet fermant", "atributo sem aspa de fechamento"),
            "Modificar columna '{}' de '{}'": ("Alter column '{}' of '{}'", "Modifier la colonne '{}' de '{}'", "Alterar coluna '{}' de '{}'"),
            "Autenticación FTP fallida: {e}": ("FTP authentication failed: {e}", "Échec de l'authentification FTP : {e}", "Falha na autenticação FTP: {e}"),
            "Engine: imara-diff (Histogram)": ("Engine: imara-diff (Histogram)", "Moteur : imara-diff (Histogram)", "Motor: imara-diff (Histogram)"),
            "No se pudo crear el commit: {e}": ("Could not create the commit: {e}", "Impossible de créer le commit : {e}", "Não foi possível criar o commit: {e}"),
            "propiedad sin separador: {line}": ("property without separator: {line}", "propriété sans séparateur : {line}", "propriedade sem separador: {line}"),
            "Error de perfil de conexión: {}": ("Connection profile error: {}", "Erreur de profil de connexion : {}", "Erro de perfil de conexão: {}"),
            "Pasar la selección a la derecha": ("Move the selection to the right", "Déplacer la sélection vers la droite", "Mover a seleção para a direita"),
            "la tabla '{}' no tiene columnas": ("the table '{}' has no columns", "la table '{}' n'a pas de colonnes", "a tabela '{}' não tem colunas"),
            "hash corrupto en el modo exacto": ("corrupted hash in exact mode", "hash corrompu en mode exact", "hash corrompido no modo exato"),
            "declaración XML/HTML sin cerrar": ("unclosed XML/HTML declaration", "déclaration XML/HTML non fermée", "declaração XML/HTML não fechada"),
            "No se pudo escribir {}: {error}": ("Could not write {}: {error}", "Impossible d'écrire {} : {error}", "Não foi possível gravar {}: {error}"),
            "Autenticación FTPS fallida: {e}": ("FTPS authentication failed: {e}", "Échec de l'authentification FTPS : {e}", "Falha na autenticação FTPS: {e}"),
            "No se pudo conectar a {}:{}: {e}": ("Could not connect to {}:{}: {e}", "Impossible de se connecter à {}:{} : {e}", "Não foi possível conectar a {}:{}: {e}"),
            "Crear manualmente la vista '{}'": ("Create the view '{}' manually", "Créez la vue '{}' manuellement", "Crie a view '{}' manualmente"),
            "fila derecha ausente en el merge": ("right row missing in merge", "ligne droite absente dans la fusion", "linha da direita ausente no merge"),
            "no se pudo conectar a {}:{}: {e}": ("could not connect to {}:{}: {e}", "impossible de se connecter à {}:{} : {e}", "não foi possível conectar a {}:{}: {e}"),
            "Pasar este bloque a la izquierda": ("Move this block to the left", "Déplacer ce bloc à gauche", "Mover este bloco para a esquerda"),
            "Error de comparación de datos: {}": ("Data comparison error: {}", "Erreur de comparaison de données : {}", "Erro de comparação de dados: {}"),
            "Pasar la selección a la izquierda": ("Move the selection to the left", "Déplacer la sélection vers la gauche", "Mover a seleção para a esquerda"),
            "No se pudo posicionar {}: {error}": ("Could not seek {}: {error}", "Impossible de positionner {} : {error}", "Não foi possível posicionar {}: {error}"),
            "No se pudo resolver «{host}»: {e}": ("Could not resolve «{host}»: {e}", "Impossible de resolver «{host}» : {e}", "Não foi possível resolver «{host}»: {e}"),
            "falta la contraseña del túnel SSH": ("missing SSH tunnel password", "mot de passe du tunnel SSH manquant", "senha do túnel SSH ausente"),
            "No se pudo decodificar {}: {error}": ("Could not decode {}: {error}", "Impossible de décoder {} : {error}", "Não foi possível decodificar {}: {error}"),
            "No se pudo serializar el JSON: {e}": ("Could not serialize the JSON: {e}", "Impossible de sérialiser le JSON : {e}", "Não foi posible serializar o JSON: {e}"),
            "Operación cancelada por el usuario": ("Operation canceled by the user", "Opération annulée par l'utilisateur", "Operação cancelada pelo usuário"),
            "No se pudo serializar el YAML: {e}": ("Could not serialize the YAML: {e}", "Impossible de sérialiser le YAML : {e}", "Não foi possível serializar o YAML: {e}"),
            "no hay ninguna credencial guardada": ("there is no saved credential", "aucune information d'identification enregistrée", "não há nenhuma credencial salva"),
            "No se pudo serializar el TOML: {e}": ("Could not serialize the TOML: {e}", "Impossible de sérialiser le TOML : {e}", "Não foi possível serializar o TOML: {e}"),
            "fila izquierda ausente en el merge": ("left row missing in merge", "ligne gauche absente dans la fusion", "linha da esquerda ausente no merge"),
            "No se pudo sincronizar {}: {error}": ("Could not sync {}: {error}", "Impossible de synchroniser {} : {error}", "Não foi possível sincronizar {}: {error}"),
            "el documento no contiene etiquetas": ("the document contains no tags", "le document ne contient pas de balises", "o documento não contém tags"),
            "Revisa el estado real del esquema": ("Review the actual schema state", "Vérifiez l'état réel du schéma", "Revise o estado real do esquema"),
            "expresión del índice '{index_name}'": ("index expression '{index_name}'", "expression de l'index '{index_name}'", "expressão do índice '{index_name}'"),
            "Ruta no válida para una rama de git": ("Invalid path for a git branch", "Chemin non valide pour une branche git", "Caminho inválido para uma branch do git"),
            "no hay columnas para comparar datos": ("there are no columns to compare data", "aucune colonne pour comparer les données", "não há colunas para comparar dados"),
            "XML inválido: falta cerrar <{open}>": ("Invalid XML: missing closing <{open}>", "XML non valide : fermeture <{open}> manquante", "XML inválido: falta fechar <{open}>"),
            "No se pudo negociar FTPS con {}: {e}": ("Could not negotiate FTPS with {}: {e}", "Impossible de négocier FTPS avec {} : {e}", "Não foi possível negociar FTPS com {}: {e}"),
            "Número no representable en TOML: {n}": ("Number not representable in TOML: {n}", "Nombre non représentable en TOML : {n}", "Número não representable em TOML: {n}"),
            "definición del índice '{index_name}'": ("definition of index '{index_name}'", "définition de l'index '{index_name}'", "definição do índice '{index_name}'"),
            "<blob {byte_len} bytes, solo tamaño>": ("<blob {byte_len} bytes, size only>", "<blob {byte_len} octets, taille seule>", "<blob {byte_len} bytes, somente tamanho>"),
            "Error de almacén de credenciales: {}": ("Credential store error: {}", "Erreur du magasin d'informations d'identification : {}", "Erro do armazém de credenciais: {}"),
            "bloque de código Markdown sin cerrar": ("unclosed Markdown code block", "bloc de code Markdown non fermé", "bloco de código Markdown não fechado"),
            "sobran bytes al final de los valores": ("extra bytes at the end of the values", "octets en trop à la fin des valeurs", "bytes em excesso no final dos valores"),
            "Los cambios se guardan en sites.json": ("Changes are saved in sites.json", "Les modifications sont enregistrées dans sites.json", "As alterações são salvas em sites.json"),
            "bloque de código Markdown sin cerrar": ("unclosed Markdown code block", "bloc de code Markdown non fermé", "bloco de código Markdown não fechado"),
            "sobran bytes al final de los valores": ("extra bytes at the end of the values", "octets en trop à la fin des valeurs", "bytes em excesso no final dos valores"),
        }
        
        if es_key in translation_map:
            en_val, fr_val, pt_val = translation_map[es_key]
        else:
            # Default: use the Spanish key as fallback (will be replaced later)
            en_val = es_key
            fr_val = es_key
            pt_val = es_key
            print(f"WARNING: No translation found for: {es_key}")
        
        en_trans[es_key] = en_val
        fr_trans[es_key] = fr_val
        pt_trans[es_key] = pt_val
        added += 1
    
    print(f'Added {added} new keys, skipped {skipped} (already existed)')
    
    # Save merged translations
    merged_final = {
        'en': en_trans,
        'fr': fr_trans,
        'pt': pt_trans
    }
    
    with open(os.path.join(base_dir, 'merged_full_merged.json'), 'w', encoding='utf-8') as f:
        json.dump(merged_final, f, ensure_ascii=False, indent=1)
    
    print(f'Total EN keys: {len(en_trans)}')
    print(f'Total FR keys: {len(fr_trans)}')
    print(f'Total PT keys: {len(pt_trans)}')

if __name__ == '__main__':
    main()
