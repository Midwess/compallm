const artifact = {
    "name": "OrganizationProviders",
    "kind": "HoudiniQuery",
    "hash": "e917249d0efa1fa026e72506be63dbe3ff4923aa8b27d29cebf8a1bf1240aadd",
    "raw": `query OrganizationProviders($providersAfter: String) {
    integratedProviders(first: 100, after: $providersAfter) {
        edges {
            node {
                id
                name
                __typename
            }
            __typename
        }
        pageInfo {
            endCursor
            hasNextPage
            __typename
        }
        __typename
    }
}
`,

    "rootType": "Query",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedProviders": {
                "type": "IntegratedProviderConnection",
                "keyRaw": "integratedProviders(first: 100, after: $providersAfter)",

                "selection": {
                    "fields": {
                        "edges": {
                            "type": "IntegratedProviderEdge",
                            "keyRaw": "edges",

                            "selection": {
                                "fields": {
                                    "node": {
                                        "type": "IntegratedProvider",
                                        "keyRaw": "node",

                                        "selection": {
                                            "fields": {
                                                "id": {
                                                    "type": "ID",
                                                    "keyRaw": "id",
                                                    "visible": true,
                                                },

                                                "name": {
                                                    "type": "String",
                                                    "keyRaw": "name",
                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "pageInfo": {
                            "type": "PageInfo",
                            "keyRaw": "pageInfo",

                            "selection": {
                                "fields": {
                                    "endCursor": {
                                        "type": "String",
                                        "keyRaw": "endCursor",
                                        "nullable": true,
                                        "visible": true,
                                    },

                                    "hasNextPage": {
                                        "type": "Boolean",
                                        "keyRaw": "hasNextPage",
                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "providersAfter": "String",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

    "policy": "CacheOrNetwork",
    "partial": false
} as const

export default artifact

export type OrganizationProviders = {
	readonly "input": OrganizationProviders$input;
	readonly "result": OrganizationProviders$result | undefined;
};

export type OrganizationProviders$result = {
	readonly integratedProviders: {
		readonly edges: ({
			readonly node: {
				readonly id: string;
				readonly name: string;
			};
		})[];
		readonly pageInfo: {
			readonly endCursor: string | null;
			readonly hasNextPage: boolean;
		};
	};
};

export type OrganizationProviders$input = {
	providersAfter?: string | null;
};

export type OrganizationProviders$unmasked = {
	readonly integratedProviders: {
		readonly edges: ({
			readonly node: {
				readonly id: string;
				readonly name: string;
				readonly __typename: "IntegratedProvider";
			};
			readonly __typename: "IntegratedProviderEdge";
		})[];
		readonly pageInfo: {
			readonly endCursor: string | null;
			readonly hasNextPage: boolean;
			readonly __typename: "PageInfo";
		};
		readonly __typename: "IntegratedProviderConnection";
	};
};

export type OrganizationProviders$artifact = typeof artifact

"HoudiniHash=e917249d0efa1fa026e72506be63dbe3ff4923aa8b27d29cebf8a1bf1240aadd"
