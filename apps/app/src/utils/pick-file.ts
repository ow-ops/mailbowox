import * as DocumentPicker from 'expo-document-picker';
import { File } from 'expo-file-system';

export async function pickFile() {
  const result = await DocumentPicker.getDocumentAsync();
  if (result.canceled) return null;
  const [asset] = result.assets;
  return asset.file ? asset.file.arrayBuffer() : new File(asset.uri).arrayBuffer();
}
