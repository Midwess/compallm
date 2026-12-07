import artifact from '$houdini/artifacts/IntegratedProviderDelete.js'
import type { IntegratedProviderDelete$result, IntegratedProviderDelete$input, IntegratedProviderDelete$optimistic } from '$houdini/artifacts/IntegratedProviderDelete.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class IntegratedProviderDeleteStore extends MutationStore<IntegratedProviderDelete$result, IntegratedProviderDelete$input, IntegratedProviderDelete$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
